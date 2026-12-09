//! UniSync canonical wire protocol v1.
//!
//! Defines strongly typed clipboard records (7 multi-representation types),
//! Hybrid Logical Clock (HLC) causal ordering, CRDT mutations, RFC 9382 SPAKE2
//! pairing envelopes, Signed Device Circle epochs, and length-prefixed CBOR
//! wire framing shared across all platforms and transports.

pub mod circle;
pub mod clipboard_download;
pub mod pairing;
pub mod types;
pub mod wire;

pub use circle::*;
pub use clipboard_download::*;
pub use pairing::*;
pub use types::*;
pub use wire::*;

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// ALPN identifier for UniSync direct QUIC & iroh streams.
pub const UNISYNC_ALPN: &[u8] = b"/unisync/sync/1";

/// mDNS / DNS-SD service type advertised on LAN and mesh VPN interfaces.
pub const MDNS_SERVICE_TYPE: &str = "_unisync._tcp.local.";

/// Default chunk size for lazy on-demand remote file streaming (1 MiB).
pub const FILE_CHUNK_SIZE: usize = 1024 * 1024;

/// Streaming chunk size for unlimited-size direct file transfers (256 KiB).
pub const STREAM_CHUNK_SIZE: usize = 256 * 1024;

/// Maximum single wire frame size (16 MiB).
pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;

/// Default inline non-file representation size cap (8 MiB).
pub const DEFAULT_MAX_INLINE_BYTES: usize = 8 * 1024 * 1024;

/// Default local file threshold above which files are referenced in place (32 MiB).
pub const DEFAULT_LOCAL_REF_THRESHOLD_BYTES: u64 = 32 * 1024 * 1024;

/// Default WAN file transfer cap (`u64::MAX` — unlimited size whenever peers are connected).
pub const DEFAULT_WAN_MAX_FILE_BYTES: u64 = u64::MAX;
