use secret_service::{blocking::SecretService, EncryptionType, Error as ServiceError};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use unisync_core::{CryptoError, PlatformSecretVault, SecretVault, StoredSecrets};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxSecretProtection {
    SecretService,
    OwnerOnlyFile,
}

pub struct LinuxSecretVault {
    store: Store,
}

enum Store {
    Keyring(Keyring),
    File(PlatformSecretVault),
}

impl LinuxSecretVault {
    /// Opens the vault for a data directory held by the caller's data-owner lock.
    /// Call on a blocking worker. Secret Service can prompt to unlock the keyring.
    pub fn open(data_dir: &Path) -> Result<Self, CryptoError> {
        fs::create_dir_all(data_dir).map_err(vault_error)?;
        let directory = fs::canonicalize(data_dir).map_err(vault_error)?;
        let legacy_path = directory.join("identity.vault");
        let legacy = PlatformSecretVault::new(&legacy_path);
        let keyring = Keyring {
            profile: blake3::hash(directory.as_os_str().as_encoded_bytes())
                .to_hex()
                .to_string(),
            marker: directory.join("identity.vault.keyring"),
        };
        let keyring_expected = keyring.marker.try_exists().map_err(vault_error)?;
        let service = match SecretService::connect(EncryptionType::Dh) {
            Ok(service) => service,
            Err(ServiceError::Unavailable) if !keyring_expected => {
                return Ok(Self {
                    store: Store::File(legacy),
                });
            }
            Err(error) => return Err(vault_error(error)),
        };

        let current = keyring.read(&service)?;
        if current.is_none() {
            if keyring_expected {
                return Err(CryptoError::Vault(
                    "UniSync's identity is missing from Secret Service. Restore the original keyring."
                        .into(),
                ));
            }
            match service.get_default_collection() {
                Ok(_) => {}
                Err(ServiceError::NoResult | ServiceError::Unavailable) => {
                    return Ok(Self {
                        store: Store::File(legacy),
                    });
                }
                Err(error) => return Err(vault_error(error)),
            }
        }
        let original = legacy.load_secrets()?;
        if let Some(original) = &original {
            if let Some(current) = &current {
                verify_identity(original, current)?;
            } else {
                keyring.save(&service, original)?;
            }
            keyring.mark_in_use()?;
            fs::remove_file(legacy_path).map_err(vault_error)?;
        } else if current.is_some() {
            keyring.mark_in_use()?;
        }

        Ok(Self {
            store: Store::Keyring(keyring),
        })
    }

    pub fn protection(&self) -> LinuxSecretProtection {
        match &self.store {
            Store::Keyring(_) => LinuxSecretProtection::SecretService,
            Store::File(_) => LinuxSecretProtection::OwnerOnlyFile,
        }
    }
}

impl SecretVault for LinuxSecretVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        match &self.store {
            Store::File(legacy) => legacy.load_secrets(),
            Store::Keyring(keyring) => {
                let service = SecretService::connect(EncryptionType::Dh).map_err(vault_error)?;
                let secrets = keyring.read(&service)?;
                if secrets.is_none() && keyring.marker.try_exists().map_err(vault_error)? {
                    return Err(CryptoError::Vault(
                        "The active UniSync identity could not be read from Secret Service.".into(),
                    ));
                }
                Ok(secrets)
            }
        }
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        match &self.store {
            Store::File(legacy) => legacy.save_secrets(secrets),
            Store::Keyring(keyring) => {
                let service = SecretService::connect(EncryptionType::Dh).map_err(vault_error)?;
                match keyring.read(&service)? {
                    Some(current) => verify_identity(secrets, &current)?,
                    None => keyring.save(&service, secrets)?,
                }
                keyring.mark_in_use()
            }
        }
    }
}

struct Keyring {
    profile: String,
    marker: PathBuf,
}

impl Keyring {
    fn attributes(&self) -> HashMap<&str, &str> {
        HashMap::from([
            ("application", "unisync"),
            ("profile", self.profile.as_str()),
            ("kind", "device-identity-v1"),
        ])
    }

    fn read(&self, service: &SecretService<'_>) -> Result<Option<StoredSecrets>, CryptoError> {
        let items = service
            .search_items(self.attributes())
            .map_err(vault_error)?;
        if items.locked.len() + items.unlocked.len() > 1 {
            return Err(CryptoError::Vault(
                "Several Secret Service entries match this UniSync data directory.".into(),
            ));
        }
        let item = match (items.unlocked.first(), items.locked.first()) {
            (Some(item), _) => item,
            (None, Some(item)) => {
                item.unlock().map_err(vault_error)?;
                item
            }
            (None, None) => return Ok(None),
        };
        let bytes = Zeroizing::new(item.get_secret().map_err(vault_error)?);
        ciborium::from_reader(bytes.as_slice())
            .map(Some)
            .map_err(|error| CryptoError::Serialization(error.to_string()))
    }

    fn save(
        &self,
        service: &SecretService<'_>,
        secrets: &StoredSecrets,
    ) -> Result<(), CryptoError> {
        let mut bytes = Zeroizing::new(Vec::new());
        ciborium::into_writer(secrets, &mut *bytes)
            .map_err(|error| CryptoError::Serialization(error.to_string()))?;
        let collection = service.get_default_collection().map_err(vault_error)?;
        if collection.is_locked().map_err(vault_error)? {
            collection.unlock().map_err(vault_error)?;
        }
        collection
            .create_item(
                "UniSync device identity",
                self.attributes(),
                &bytes,
                false,
                "application/cbor",
            )
            .map_err(vault_error)?;
        let saved = self.read(service)?.ok_or_else(|| {
            CryptoError::Vault("The new UniSync keyring entry could not be verified.".into())
        })?;
        verify_identity(secrets, &saved)
    }

    fn mark_in_use(&self) -> Result<(), CryptoError> {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.marker)
        {
            Ok(file) => {
                file.sync_all().map_err(vault_error)?;
                // Persist the marker before removing the source vault. The marker contains no keys.
                if let Some(directory) = self.marker.parent() {
                    File::open(directory)
                        .and_then(|dir| dir.sync_all())
                        .map_err(vault_error)?;
                }
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(vault_error(error)),
        }
    }
}

fn verify_identity(expected: &StoredSecrets, actual: &StoredSecrets) -> Result<(), CryptoError> {
    if expected.ed25519_secret == actual.ed25519_secret
        && expected.x25519_secret == actual.x25519_secret
        && expected.db_master_key == actual.db_master_key
        && expected.blob_master_key == actual.blob_master_key
    {
        Ok(())
    } else {
        Err(CryptoError::Vault(
            "The file and Secret Service contain different UniSync identities. Both were preserved."
                .into(),
        ))
    }
}

fn vault_error(error: impl std::fmt::Display) -> CryptoError {
    CryptoError::Vault(error.to_string())
}
