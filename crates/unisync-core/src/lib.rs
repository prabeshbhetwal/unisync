//! UniSync shared core engine (`unisync-core`).
//!
//! Pure-Rust core compiled natively for macOS, Windows, Linux, Android (UniFFI), and iOS (UniFFI).

pub mod backup;
#[cfg(feature = "android-migration")]
pub mod android_migration;
pub mod blob_store;
pub mod circle;
pub mod clock;
pub mod crypto;
pub mod engine;
pub mod iroh_transport;
pub mod network;
pub mod otp;
pub mod otp_imap;
pub mod pairing;
pub mod policy;
pub mod relay_client;
pub mod smart;
pub mod spaces;
pub mod storage;
pub mod team_circle;
pub mod team_join;
pub mod team_shield;
pub mod team_storage;
pub mod transfer;
pub mod updater;
pub mod url_preview;

pub use backup::*;
pub use blob_store::*;
pub use circle::*;
pub use clock::*;
pub use crypto::*;
pub use engine::*;
pub use iroh_transport::*;
pub use network::*;
pub use otp::*;
pub use otp_imap::*;
pub use pairing::*;
pub use policy::*;
pub use relay_client::*;
pub use smart::*;
pub use spaces::*;
pub use storage::*;
pub use team_circle::*;
pub use team_join::*;
pub use team_shield::*;
pub use team_storage::*;
pub use transfer::*;
pub use updater::*;
pub use url_preview::*;
pub use unisync_protocol as protocol;
