//! Shared CLI protocol. The `unisync` binary and the desktop app both use
//! [`serve_owner_ipc`] so a command reaches the single engine that owns the data directory.

mod ipc;

pub use ipc::{load_owner_endpoint, serve_owner_ipc, transact, IpcRequest, IpcResponse, OwnerIpc};
