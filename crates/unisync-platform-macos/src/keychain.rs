use crate::ffi;
use std::fs;
use std::path::Path;
use unisync_core::{CryptoError, DeviceIdentity, PlatformSecretVault, SecretVault, StoredSecrets};
use zeroize::Zeroize;

const ERR_SEC_SUCCESS: i32 = 0;
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

/// macOS Keychain-backed implementation of [`unisync_core::SecretVault`].
///
/// Stores UniSync's `StoredSecrets` (Ed25519 identity, X25519 key, SQLCipher DB master key,
/// and blob store master key) using the Security framework (`SecItemAdd` / `SecItemCopyMatching`
/// / `SecItemUpdate`) with `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`.
#[derive(Debug, Clone)]
pub struct KeychainSecretVault {
    service: String,
    account: String,
}

impl Default for KeychainSecretVault {
    fn default() -> Self {
        Self::new()
    }
}

impl KeychainSecretVault {
    pub const DEFAULT_SERVICE: &'static str = "com.unisync.desktop";
    pub const DEFAULT_ACCOUNT: &'static str = "device-identity-v1";

    pub fn new() -> Self {
        Self {
            service: Self::DEFAULT_SERVICE.to_string(),
            account: Self::DEFAULT_ACCOUNT.to_string(),
        }
    }

    pub fn with_service_and_account(
        service: impl Into<String>,
        account: impl Into<String>,
    ) -> Self {
        Self {
            service: service.into(),
            account: account.into(),
        }
    }

    pub fn service(&self) -> &str {
        &self.service
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    /// Loads an existing device identity from Keychain or creates and seals a new one.
    pub fn load_or_create_identity(&self) -> Result<DeviceIdentity, CryptoError> {
        if let Some(secrets) = self.load_secrets()? {
            return Ok(DeviceIdentity::from_secrets(secrets));
        }
        let id = DeviceIdentity::generate();
        self.save_secrets(id.secrets())?;
        Ok(id)
    }

    /// Removes the stored Keychain entry if present (no-op if already absent).
    pub fn delete_secrets(&self) -> Result<(), CryptoError> {
        let status = unsafe {
            ffi::unisync_macos_keychain_delete(
                self.service.as_ptr(),
                self.service.len(),
                self.account.as_ptr(),
                self.account.len(),
            )
        };
        if status == ERR_SEC_SUCCESS || status == ERR_SEC_ITEM_NOT_FOUND {
            Ok(())
        } else {
            Err(CryptoError::Vault(format!(
                "SecItemDelete failed with OSStatus {status}"
            )))
        }
    }

    /// Copies the legacy identity into Keychain and verifies it before removing the file.
    /// A different identity already in Keychain leaves both copies available.
    pub fn migrate_from_file(&self, legacy_path: &Path) -> Result<bool, CryptoError> {
        let legacy = PlatformSecretVault::new(legacy_path);
        let Some(original) = legacy.load_secrets()? else {
            return Ok(false);
        };
        let (stored, migrated) = match self.load_secrets()? {
            Some(stored) => (stored, false),
            None => {
                self.save_secrets(&original)?;
                let verified = self.load_secrets()?.ok_or_else(|| {
                    CryptoError::Vault("The migrated Keychain identity could not be read back".into())
                })?;
                (verified, true)
            }
        };
        if original.ed25519_secret != stored.ed25519_secret
            || original.x25519_secret != stored.x25519_secret
            || original.db_master_key != stored.db_master_key
            || original.blob_master_key != stored.blob_master_key
        {
            return Err(CryptoError::Vault(
                "The file and Keychain hold different UniSync identities. Both were preserved.".into(),
            ));
        }
        fs::remove_file(legacy_path).map_err(|error| {
            CryptoError::Vault(format!("Could not remove the verified legacy vault: {error}"))
        })?;
        Ok(migrated)
    }
}

impl SecretVault for KeychainSecretVault {
    fn load_secrets(&self) -> Result<Option<StoredSecrets>, CryptoError> {
        let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
            ffi::unisync_macos_keychain_get(
                self.service.as_ptr(),
                self.service.len(),
                self.account.as_ptr(),
                self.account.len(),
                out_ptr,
                out_len,
            )
        });

        match status {
            ERR_SEC_SUCCESS => {
                let mut plain = buf.to_vec();
                let res: Result<StoredSecrets, CryptoError> =
                    ciborium::from_reader(plain.as_slice())
                        .map_err(|e| CryptoError::Serialization(e.to_string()));
                plain.zeroize();
                Ok(Some(res?))
            }
            ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            other => Err(CryptoError::Vault(format!(
                "SecItemCopyMatching failed with OSStatus {other}"
            ))),
        }
    }

    fn save_secrets(&self, secrets: &StoredSecrets) -> Result<(), CryptoError> {
        let mut plain = Vec::new();
        ciborium::into_writer(secrets, &mut plain)
            .map_err(|e| CryptoError::Serialization(e.to_string()))?;

        let status = unsafe {
            ffi::unisync_macos_keychain_set(
                self.service.as_ptr(),
                self.service.len(),
                self.account.as_ptr(),
                self.account.len(),
                plain.as_ptr(),
                plain.len(),
            )
        };
        plain.zeroize();

        if status == ERR_SEC_SUCCESS {
            Ok(())
        } else {
            Err(CryptoError::Vault(format!(
                "SecItemAdd/SecItemUpdate failed with OSStatus {status}"
            )))
        }
    }
}
