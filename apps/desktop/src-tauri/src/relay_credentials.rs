use std::path::Path;
use uuid::Uuid;

pub(super) fn store(data_dir: &Path, token: &str) -> Result<Uuid, String> {
    let id = Uuid::now_v7();
    platform::store(data_dir, id, token)?;
    Ok(id)
}

pub(super) fn read(data_dir: &Path, id: Uuid) -> Result<String, String> {
    platform::read(data_dir, id)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::path::PathBuf;

    fn credential_path(data_dir: &Path, id: Uuid) -> PathBuf {
        data_dir.join(format!("relay-{id}.vault"))
    }

    pub(super) fn store(data_dir: &Path, id: Uuid, token: &str) -> Result<(), String> {
        let sealed = crate::otp_bridge::seal_windows_secret(data_dir, token.as_bytes())?;
        crate::write_prefs_file(&credential_path(data_dir, id), &sealed)
    }

    pub(super) fn read(data_dir: &Path, id: Uuid) -> Result<String, String> {
        let bytes = std::fs::read(credential_path(data_dir, id))
            .map_err(|_| "Could not read the relay credential.")?;
        let token = crate::otp_bridge::unseal_windows_secret(data_dir, &bytes)?;
        std::str::from_utf8(&token)
            .map(str::to_owned)
            .map_err(|_| "The relay credential is invalid.".into())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr};

    const SERVICE: &str = "UniSync relay credential";

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainAddGenericPassword(
            keychain: *const c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: u32,
            password: *const u8,
            item: *mut *const c_void,
        ) -> i32;
        fn SecKeychainFindGenericPassword(
            keychain_or_array: *const c_void,
            service_len: u32,
            service: *const u8,
            account_len: u32,
            account: *const u8,
            password_len: *mut u32,
            password: *mut *mut c_void,
            item: *mut *const c_void,
        ) -> i32;
        fn SecKeychainItemFreeContent(attributes: *mut c_void, data: *mut c_void) -> i32;
    }

    pub(super) fn store(_dir: &Path, id: Uuid, token: &str) -> Result<(), String> {
        let account = id.to_string();
        let status = unsafe {
            SecKeychainAddGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                token
                    .len()
                    .try_into()
                    .map_err(|_| "Relay credential is too long.")?,
                token.as_ptr(),
                ptr::null_mut(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err("Could not save the relay credential to macOS Keychain.".into())
        }
    }

    pub(super) fn read(_dir: &Path, id: Uuid) -> Result<String, String> {
        let account = id.to_string();
        let mut len = 0u32;
        let mut data = ptr::null_mut();
        let status = unsafe {
            SecKeychainFindGenericPassword(
                ptr::null(),
                SERVICE.len() as u32,
                SERVICE.as_ptr(),
                account.len() as u32,
                account.as_ptr(),
                &mut len,
                &mut data,
                ptr::null_mut(),
            )
        };
        if status != 0 || data.is_null() {
            return Err("Could not read the relay credential from macOS Keychain.".into());
        }
        unsafe {
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), len as usize);
            let token = std::str::from_utf8(bytes).map(str::to_owned);
            SecKeychainItemFreeContent(ptr::null_mut(), data);
            token.map_err(|_| "The relay credential is invalid.".into())
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::{
        io::{Read, Write},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    fn run(args: &[&str], id: Uuid, new_token: Option<&str>) -> Result<String, String> {
        const UNAVAILABLE: &str = "The system credential store is unavailable. Start your Secret Service and install secret-tool to save a relay credential.";
        let mut child = Command::new("secret-tool")
            .args(args)
            .args(["application", "unisync", "relay_id", &id.to_string()])
            .stdin(if new_token.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE.to_string())?;
        if let Some(token) = new_token {
            if let Some(mut pipe) = child.stdin.take() {
                if pipe.write_all(token.as_bytes()).is_err() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(UNAVAILABLE.into());
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return Err(UNAVAILABLE.into()),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(UNAVAILABLE.into());
                }
            }
        }
        let mut secret = String::new();
        if let Some(pipe) = child.stdout.take() {
            pipe.take(16 * 1024)
                .read_to_string(&mut secret)
                .map_err(|_| UNAVAILABLE)?;
        }
        Ok(secret.trim_end_matches(['\r', '\n']).to_string())
    }

    pub(super) fn store(_dir: &Path, id: Uuid, token: &str) -> Result<(), String> {
        // A relay token is sent as an HTTP header. Keep process input small enough
        // to write without waiting for the credential service to consume it.
        if token.len() > 4096 {
            return Err("Relay credential is too long.".into());
        }
        run(
            &["store", "--label=UniSync relay credential"],
            id,
            Some(token),
        )
        .map(|_| ())
    }

    pub(super) fn read(_dir: &Path, id: Uuid) -> Result<String, String> {
        run(&["lookup"], id, None)
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;

    pub(super) fn store(_dir: &Path, _id: Uuid, _token: &str) -> Result<(), String> {
        Err("The system credential store is unavailable.".into())
    }

    pub(super) fn read(_dir: &Path, _id: Uuid) -> Result<String, String> {
        Err("The system credential store is unavailable.".into())
    }
}
