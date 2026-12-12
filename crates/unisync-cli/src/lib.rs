//! Shared CLI protocol. The `unisync` binary and the desktop app both use
//! [`serve_owner_ipc`] so a command reaches the single engine that owns the data directory.

mod ipc;
pub mod native_host;

pub use ipc::{load_owner_endpoint, serve_owner_ipc, transact, IpcRequest, IpcResponse, OwnerIpc};
pub use native_host::{
    handle_native_message, read_native_message, run_native_host_stdio, serve_native_host_io,
    write_native_message, MAX_NATIVE_MESSAGE_BYTES,
};
