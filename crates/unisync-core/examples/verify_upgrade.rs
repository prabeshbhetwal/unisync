//! Check that a desktop upgrade preserved the paired identity, signed head and
//! existing clipboard records. Both profiles are opened read-only. New test
//! records in the upgraded profile are allowed and no clipboard data is printed.
use rusqlite::{Connection, OpenFlags};
use std::error::Error;
use std::path::Path;
use unisync_core::{DeviceIdentity, PlatformSecretVault, SecretVault};
use unisync_protocol::CircleSnapshot;

fn read_profile(dir: &Path) -> Result<(DeviceIdentity, Connection), Box<dyn Error>> {
    let secrets = PlatformSecretVault::new(dir.join("identity.vault"))
        .load_secrets()?
        .ok_or("missing existing identity")?;
    let identity = DeviceIdentity::from_secrets(secrets);
    let db = Connection::open_with_flags(dir.join("unisync.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    #[cfg(feature = "sqlcipher")]
    {
        unisync_sqlcipher::init();
        db.pragma_update(
            None,
            "key",
            format!("x'{}'", hex::encode(identity.db_master_key())),
        )?;
    }
    db.execute_batch("PRAGMA query_only=ON; BEGIN")?;
    Ok((identity, db))
}

fn head(db: &Connection) -> Result<CircleSnapshot, Box<dyn Error>> {
    let bytes: Vec<u8> = db.query_row(
        "SELECT snapshot_cbor FROM circle_state WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    Ok(ciborium::from_reader(bytes.as_slice())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: verify_upgrade ORIGINAL_PROFILE UPGRADED_PROFILE".into());
    }
    let (original_id, original) = read_profile(Path::new(&args[0]))?;
    let (upgraded_id, upgraded) = read_profile(Path::new(&args[1]))?;
    if original_id.device_id() != upgraded_id.device_id() {
        return Err("device identity changed".into());
    }
    let before = head(&original)?;
    let after = head(&upgraded)?;
    if !after.epoch_chain.starts_with(&before.epoch_chain)
        || after.latest_epoch != before.latest_epoch
    {
        return Err("signed circle head or history changed".into());
    }
    if after.circle_secret_epoch_key != before.circle_secret_epoch_key {
        return Err("circle key changed".into());
    }
    let mut source = original.prepare("SELECT id, record_cbor FROM paste_items ORDER BY id")?;
    let mut target = upgraded.prepare("SELECT record_cbor FROM paste_items WHERE id=?1")?;
    let mut rows = source.query([])?;
    let mut preserved = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let old: Vec<u8> = row.get(1)?;
        let new: Vec<u8> = target.query_row([id], |r| r.get(0))?;
        if old != new {
            return Err("existing clipboard record changed".into());
        }
        preserved += 1;
    }
    println!(
        "Preserved device {}, circle {}, epoch {}, and {} existing records",
        upgraded_id.device_id(),
        after.latest_epoch.body.circle_id,
        after.latest_epoch.body.epoch,
        preserved
    );
    Ok(())
}
