use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn init_diagnostics(data_dir: PathBuf) {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

    let (sender, receiver) = std::sync::mpsc::sync_channel::<Diagnostic>(64);
    let _ = std::thread::Builder::new()
        .name("unisync-desktop-log".into())
        .spawn(move || {
            for event in receiver {
                let _ = append_diagnostic(
                    &data_dir,
                    &format!("{} {}:{}", event.level, event.target, event.line),
                );
            }
        });
    let _ = tracing_subscriber::registry()
        .with(EnvFilter::new("unisync=info,warn"))
        .with(tracing_subscriber::fmt::layer())
        .with(LocalDiagnostics(sender))
        .try_init();
}

struct Diagnostic {
    level: tracing::Level,
    target: &'static str,
    line: u32,
}

struct LocalDiagnostics(std::sync::mpsc::SyncSender<Diagnostic>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LocalDiagnostics {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let metadata = event.metadata();
        if *metadata.level() <= tracing::Level::WARN {
            // Event fields may contain clipboard content or personal paths.
            let _ = self.0.try_send(Diagnostic {
                level: *metadata.level(),
                target: metadata.target(),
                line: metadata.line().unwrap_or(0),
            });
        }
    }
}

pub(super) fn fail(data_dir: &Path, reason: &str) -> ! {
    let log = append_diagnostic(data_dir, reason)
        .or_else(|_| append_diagnostic(&std::env::temp_dir().join("UniSync"), reason));
    let detail = match log {
        Ok(path) => format!("\n\nStartup log: {}", path.display()),
        Err(_) => "\n\nThe startup log could not be written.".into(),
    };
    show_message(&format!("UniSync could not start.\n\n{reason}{detail}"));
    std::process::exit(1)
}

pub(super) fn append_diagnostic(dir: &Path, reason: &str) -> std::io::Result<PathBuf> {
    static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = crate::lock_unpoisoned(&LOG_LOCK);
    fs::create_dir_all(dir)?;
    let path = dir.join("desktop.log");
    if fs::metadata(&path).is_ok_and(|info| info.len() >= 512 * 1024) {
        fs::rename(&path, dir.join("desktop.previous.log"))?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut log = options.open(&path)?;
    writeln!(
        log,
        "[{}] UniSync {}: {reason}",
        crate::paste_stack::now_unix_ms(),
        env!("CARGO_PKG_VERSION")
    )?;
    log.sync_all()?;
    Ok(path)
}

#[cfg(windows)]
pub(super) fn show_message(message: &str) {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND},
    };
    let text: Vec<_> = message.encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("UniSync"),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
        );
    }
}

#[cfg(target_os = "macos")]
pub(super) fn show_message(message: &str) {
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display alert \"UniSync\" message (item 1 of argv) as warning",
            "-e",
            "end run",
            "--",
            message,
        ])
        .status();
}

#[cfg(target_os = "linux")]
pub(super) fn show_message(message: &str) {
    use gtk::prelude::*;
    if gtk::is_initialized_main_thread() || gtk::init().is_ok() {
        let dialog = gtk::MessageDialog::builder()
            .title("UniSync")
            .text(message)
            .message_type(gtk::MessageType::Warning)
            .buttons(gtk::ButtonsType::Close)
            .modal(true)
            .build();
        gtk::glib::MainContext::default().block_on(dialog.run_future());
        dialog.close();
    } else {
        eprintln!("{message}");
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(super) fn show_message(message: &str) {
    eprintln!("{message}");
}
