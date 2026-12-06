//! UniSync shared core engine (`unisync-core`).
//!
//! Pure-Rust core compiled natively for macOS, Windows, Linux, Android (UniFFI), and iOS (UniFFI).

pub mod backup;
pub mod blob_store;
pub mod circle;
pub mod clock;
pub mod crypto;
pub mod engine;
pub mod iroh_transport;
pub mod network;
pub mod pairing;
pub mod policy;
pub mod relay_client;
pub mod storage;

pub use backup::*;
pub use blob_store::*;
pub use circle::*;
pub use clock::*;
pub use crypto::*;
pub use engine::*;
pub use iroh_transport::*;
pub use network::*;
pub use pairing::*;
pub use policy::*;
pub use relay_client::*;
pub use storage::*;
pub use unisync_protocol as protocol;
