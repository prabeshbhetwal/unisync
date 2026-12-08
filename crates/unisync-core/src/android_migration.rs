//! Encrypted export and atomic restore of Android's pre-release UniSync profile.

use crate::{crypto::StoredSecrets, Storage};
use age::secrecy::SecretString;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path};
use zeroize::Zeroizing;

const PROFILE_DIR: &str = "unisync-data";
const MIN_PASSPHRASE_LENGTH: usize = 12;
const MAX_FILES: u64 = 100_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;
// Keep passphrase derivation within Android's memory budget.
const SCRYPT_WORK_FACTOR: u8 = 17;

pub type MigrationResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct MigrationSummary {
    pub files: u64,
    pub bytes: u64,
}

pub fn encrypt_android_profile(
    tar_stream: impl Read,
    destination: impl Write,
    passphrase: &str,
) -> MigrationResult<()> {
    if passphrase.chars().count() < MIN_PASSPHRASE_LENGTH {
        return Err("Use a migration passphrase of at least 12 characters".into());
    }
    let mut recipient = age::scrypt::Recipient::new(SecretString::from(passphrase.to_owned()));
    recipient.set_work_factor(SCRYPT_WORK_FACTOR);
    let encryptor =
        age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))?;
    let mut writer = encryptor.wrap_output(destination)?;
    io::copy(&mut tar_stream.take(MAX_BYTES + 1), &mut writer).and_then(|n| {
        if n > MAX_BYTES {
            Err(io::Error::other("Android migration archive is too large"))
        } else {
            Ok(())
        }
    })?;
    writer.finish()?;
    Ok(())
}

pub fn verify_android_profile(
    encrypted: impl Read,
    passphrase: &str,
) -> MigrationResult<MigrationSummary> {
    let stage = tempfile::tempdir()?;
    read_archive(encrypted, passphrase, stage.path(), false)
}

/// Restores into a fresh Android install. A failed restore leaves the destination absent.
pub fn restore_android_profile(
    encrypted: impl Read,
    passphrase: &str,
    destination: &Path,
) -> MigrationResult<MigrationSummary> {
    ensure_absent(destination)?;
    let parent = destination.parent().ok_or("Invalid Android profile path")?;
    let stage = tempfile::Builder::new()
        .prefix("unisync-migration-")
        .tempdir_in(parent)?;
    let summary = read_archive(encrypted, passphrase, stage.path(), true)?;
    let profile = stage.path().join(PROFILE_DIR);
    ensure_absent(destination)?;
    fs::rename(profile, destination)?;
    Ok(summary)
}

fn ensure_absent(path: &Path) -> MigrationResult<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err("Restore requires a fresh UniSync installation".into()),
    }
}

fn read_archive(
    encrypted: impl Read,
    passphrase: &str,
    staging: &Path,
    restore: bool,
) -> MigrationResult<MigrationSummary> {
    // age cannot initialize its localized error messages on Android.
    let decryptor =
        age::Decryptor::new(encrypted).map_err(|_| "Cannot read the encrypted migration backup")?;
    if !decryptor.is_scrypt() {
        return Err("Expected a passphrase-encrypted Android migration archive".into());
    }
    let mut identity = age::scrypt::Identity::new(SecretString::from(passphrase.to_owned()));
    identity.set_max_work_factor(SCRYPT_WORK_FACTOR);
    let decrypted = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|_| {
            "Could not decrypt the migration backup. Check the passphrase and try again."
        })?;
    let mut archive = tar::Archive::new(decrypted);
    let mut summary = MigrationSummary::default();
    let mut paths = std::collections::HashSet::new();
    let mut secrets = None;
    let mut db_found = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let kind = entry.header().entry_type();
        if !(path.starts_with(PROFILE_DIR)
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            && (kind.is_dir() || kind.is_file()))
        {
            return Err("Unexpected path or file type in Android migration archive".into());
        }
        if !paths.insert(path.clone()) || paths.len() as u64 > MAX_FILES {
            return Err("Duplicate or excessive entries in Android migration archive".into());
        }
        let size = entry.size();
        summary.bytes = summary
            .bytes
            .checked_add(size)
            .filter(|n| *n <= MAX_BYTES)
            .ok_or("Android migration archive is too large")?;
        let output = staging.join(&path);
        if kind.is_dir() {
            if restore {
                fs::create_dir_all(&output)?;
            }
            continue;
        }
        summary.files += 1;
        if path == Path::new("unisync-data/identity.vault") {
            if !(1..=16_384).contains(&size) {
                return Err("Invalid Android identity vault size".into());
            }
            let mut bytes = Zeroizing::new(Vec::new());
            entry.read_to_end(&mut bytes)?;
            secrets = Some(
                ciborium::from_reader::<StoredSecrets, _>(bytes.as_slice())
                    .map_err(|_| "The migration archive has an invalid Android identity vault")?,
            );
            if restore {
                new_file(&output)?.write_all(&bytes)?;
            }
            continue;
        }
        let is_database = path == Path::new("unisync-data/unisync.db");
        db_found |= is_database && size > 0;
        // Desktop verification only stages SQLCipher files. The private keys stay in memory.
        let is_transient_index = path == Path::new("unisync-data/unisync.db-shm");
        if (restore && !is_transient_index)
            || is_database
            || path == Path::new("unisync-data/unisync.db-wal")
        {
            io::copy(&mut entry, &mut new_file(&output)?)?;
        } else {
            io::copy(&mut entry, &mut io::sink())?;
        }
    }
    // Read the remaining tar padding so age authenticates the entire input.
    let mut trailing = archive.into_inner();
    let mut padding = [0; 8192];
    loop {
        let count = trailing.read(&mut padding)?;
        if count == 0 {
            break;
        }
        if padding[..count].iter().any(|byte| *byte != 0) {
            return Err("Unexpected trailing data in Android migration archive".into());
        }
    }
    if !db_found {
        return Err("The archive is missing the Android identity or clipboard database".into());
    }
    let secrets = secrets.ok_or("The archive is missing the Android identity vault")?;
    let storage = Storage::open(
        &staging.join(PROFILE_DIR).join("unisync.db"),
        &secrets.db_master_key,
    )?;
    storage.load_circle_snapshot()?;
    Ok(summary)
}

fn new_file(path: &Path) -> io::Result<File> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("File has no parent directory"))?;
    fs::create_dir_all(parent)?;
    OpenOptions::new().create_new(true).write(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlobStore, DeviceIdentity, EngineConfig, UniSyncEngine};
    use unisync_protocol::PlatformKind;

    const PASSPHRASE: &str = "fixture passphrase for Android migration";

    #[tokio::test]
    async fn restore_preserves_legacy_identity_circle_history_and_blobs() {
        use crate::crypto::{PlatformSecretVault, SecretVault};

        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("old").join(PROFILE_DIR);
        let mut config = EngineConfig::default_for(
            original.clone(),
            "Fixture Android".into(),
            PlatformKind::Android,
        );
        config.bind_addr = "127.0.0.1:0".parse().unwrap();
        config.enable_iroh = false;
        config.enable_mdns = false;
        let engine = UniSyncEngine::start(config).await.unwrap();
        let id = engine.device_id();
        let signed_circle = engine.circle_snapshot().unwrap();
        let item = engine
            .capture_local_text(
                "migration fixture clipboard".into(),
                None,
                None,
                &crate::policy::ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let secrets = PlatformSecretVault::new(original.join("identity.vault"))
            .load_secrets()
            .unwrap()
            .unwrap();
        let blobs = BlobStore::new(original.join("blobs"), secrets.blob_master_key).unwrap();
        let blob = blobs.put_bytes(b"migration fixture blob").unwrap();
        engine.shutdown();
        drop(engine);

        // v0.2.0 Android stored CBOR directly in its app-private vault.
        let mut android_vault = File::create(original.join("identity.vault")).unwrap();
        ciborium::into_writer(&secrets, &mut android_vault).unwrap();
        drop(android_vault);
        let mut tar = tar::Builder::new(Vec::new());
        tar.append_dir_all(PROFILE_DIR, &original).unwrap();
        let plaintext = Zeroizing::new(tar.into_inner().unwrap());
        let mut encrypted = Vec::new();
        encrypt_android_profile(plaintext.as_slice(), &mut encrypted, PASSPHRASE).unwrap();
        assert!(
            verify_android_profile(encrypted.as_slice(), PASSPHRASE)
                .unwrap()
                .files
                >= 3
        );

        let destination = temp.path().join("restored");
        let error =
            restore_android_profile(encrypted.as_slice(), "incorrect passphrase", &destination)
                .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Could not decrypt the migration backup. Check the passphrase and try again."
        );
        assert!(!destination.exists());
        restore_android_profile(encrypted.as_slice(), PASSPHRASE, &destination).unwrap();
        let vault_bytes = Zeroizing::new(fs::read(destination.join("identity.vault")).unwrap());
        let identity =
            DeviceIdentity::from_secrets(ciborium::from_reader(vault_bytes.as_slice()).unwrap());
        assert_eq!(identity.device_id(), id);
        let storage =
            Storage::open(&destination.join("unisync.db"), identity.db_master_key()).unwrap();
        assert_eq!(
            storage.load_circle_snapshot().unwrap().unwrap(),
            signed_circle
        );
        assert_eq!(storage.get_item(item.id).unwrap().unwrap(), item);
        let blobs = BlobStore::new(destination.join("blobs"), *identity.blob_master_key()).unwrap();
        assert_eq!(blobs.get_bytes(&blob).unwrap(), b"migration fixture blob");
        assert!(restore_android_profile(encrypted.as_slice(), PASSPHRASE, &destination).is_err());
    }
}
