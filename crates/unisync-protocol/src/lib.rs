//! UniSync canonical wire protocol v1.
//!
//! Defines strongly typed clipboard records (7 multi-representation types),
//! Hybrid Logical Clock (HLC) causal ordering, CRDT mutations, RFC 9382 SPAKE2
//! pairing envelopes, Signed Device Circle epochs, and length-prefixed CBOR
//! wire framing shared across all platforms and transports.

pub mod circle;
pub mod clipboard_download;
pub mod pairing;
pub mod remote_control;
pub mod team;
pub mod types;
pub mod wire;

pub use circle::*;
pub use clipboard_download::*;
pub use pairing::*;
pub use remote_control::*;
pub use team::*;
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

/// Dedicated QUIC ALPN for authenticated Team Circle control, epoch sync & selective batch dispatch.
/// NEVER shares a handler or cert verifier with `UNISYNC_ALPN` (`/unisync/sync/1`).
pub const TEAM_DISPATCH_ALPN: &[u8] = b"/unisync/team/1";

/// Dedicated QUIC ALPN for RFC 9382 SPAKE2 Team Circle joining (Room Code / QR).
pub const TEAM_JOIN_ALPN: &[u8] = b"/unisync/team/join/1";

/// Dedicated QUIC ALPN for LAN-only Nearby Host Approval joining (SAS + 4-tile Motif).
pub const TEAM_NEARBY_JOIN_ALPN: &[u8] = b"/unisync/team/nearby/1";

/// Separate mDNS service type for Team Circle discovery & blinded presence beacons.
pub const MDNS_TEAM_SERVICE_TYPE: &str = "_unisync-team._tcp.local.";

/// QR URI prefix for Team Circle invitations (`unisync://team/v1/<base64url-cbor>`).
pub const TEAM_QR_URI_PREFIX: &str = "unisync://team/v1/";

/// Maximum UTF-8 byte length for a Team Circle name or user display name.
pub const MAX_TEAM_NAME_BYTES: usize = 64;

/// Maximum items permitted in a single `TeamDispatchOffer` to bound manifest framing.
pub const MAX_TEAM_DISPATCH_ITEMS: usize = 256;
