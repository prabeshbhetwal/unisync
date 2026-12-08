use clap::Subcommand;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use unisync_core::android_migration::{
    encrypt_android_profile, verify_android_profile, MigrationResult, MigrationSummary,
};
use zeroize::Zeroizing;

const LEGACY_PACKAGE: &str = "org.unisync.android";

#[derive(Subcommand)]
pub(crate) enum MigrationCommand {
    /// Stop the old app and save an encrypted copy of its profile. The old app stays installed.
    Export {
        /// Exact phone identifier shown by adb devices.
        #[arg(long)]
        device: String,
        archive: PathBuf,
    },
    /// Authenticate a migration archive before uninstalling the old APK.
    Verify { archive: PathBuf },
}

pub(crate) fn run(command: MigrationCommand) -> MigrationResult<()> {
    let passphrase = Zeroizing::new(rpassword::prompt_password("Migration passphrase: ")?);
    let summary = match command {
        MigrationCommand::Export { device, archive } => {
            let confirmation = Zeroizing::new(rpassword::prompt_password("Confirm passphrase: ")?);
            if *confirmation != *passphrase || passphrase.chars().count() < 12 {
                return Err("Passphrases must match and contain at least 12 characters".into());
            }
            export(&device, &archive, &passphrase)?
        }
        MigrationCommand::Verify { archive } => {
            verify_android_profile(File::open(archive)?, &passphrase)?
        }
    };
    println!(
        "Verified {} files ({} bytes).",
        summary.files, summary.bytes
    );
    Ok(())
}

fn export(device: &str, output: &Path, passphrase: &str) -> MigrationResult<MigrationSummary> {
    match std::fs::symlink_metadata(output) {
        Ok(_) => return Err("The migration archive already exists".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let directory = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut pending = tempfile::NamedTempFile::new_in(directory)?;
    let status = adb(device)
        .args([
            "shell",
            "run-as",
            LEGACY_PACKAGE,
            "test",
            "-s",
            "files/unisync-data/identity.vault",
        ])
        .status()?;
    if !status.success() {
        return Err("Cannot read the old debugging build's UniSync profile on this device".into());
    }
    let status = adb(device)
        .args(["shell", "am", "force-stop", LEGACY_PACKAGE])
        .status()?;
    if !status.success() {
        return Err("Could not stop the old UniSync app for a consistent backup".into());
    }
    let mut child = adb(device)
        .args([
            "exec-out",
            "run-as",
            LEGACY_PACKAGE,
            "tar",
            "-C",
            "files",
            "-cf",
            "-",
            "unisync-data",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let stream = child.stdout.take().expect("piped export stream");
    let result = encrypt_android_profile(stream, pending.as_file_mut(), passphrase);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err("The phone did not finish reading the old profile".into());
    }
    pending.as_file().sync_all()?;
    let summary = verify_android_profile(pending.reopen()?, passphrase)?;
    pending.persist_noclobber(output)?;
    Ok(summary)
}

fn adb(device: &str) -> Command {
    let mut command = Command::new("adb");
    command.args(["-s", device]);
    command
}
