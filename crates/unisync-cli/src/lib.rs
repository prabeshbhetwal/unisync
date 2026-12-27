//! Shared CLI protocol. The `unisync` binary and the desktop app both use
//! [`serve_owner_ipc`] (or [`serve_owner_ipc_with_overlay_handler`] when a GUI surface is
//! available) so a command reaches the single engine that owns the data directory.

mod ipc;
pub mod native_host;

pub use ipc::{
    add_clipboard_text, transact_without_overwrite, StagedOutput,
    acquire_and_cleanup_stale_owner_endpoint, dispatch_ipc_local, has_owner_endpoint,
    load_owner_endpoint, remove_owner_endpoint_file, restrict_file_to_owner, serve_owner_ipc,
    serve_owner_ipc_with_overlay_handler, transact, DaemonEventMonitor, DaemonEventStats,
    IpcRequest, IpcResponse, OverlayHandler, OverlayTrigger, OwnerIpc,
};
pub use native_host::{
    handle_native_message, read_native_message, run_native_host_stdio, serve_native_host_io,
    write_native_message, MAX_NATIVE_MESSAGE_BYTES,
};
