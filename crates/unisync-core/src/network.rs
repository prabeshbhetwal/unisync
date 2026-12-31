#![allow(deprecated)]
use crate::circle::CircleManager;
use crate::clock::now_unix_ms;
use crate::crypto::DeviceIdentity;
use crate::team_circle::TeamCircleRegistry;
use crate::team_join::TEAM_NEARBY_EKM_LABEL;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use quinn::{ClientConfig, Endpoint, RecvStream, SendStream, ServerConfig};
use rcgen::{CertificateParams, DistinguishedName, KeyPair, PKCS_ED25519};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::ring::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName as RustlsDn, SignatureScheme};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, RwLock};
use thiserror::Error;
use tokio::sync::mpsc;
use unisync_protocol::{
    decode_payload, decode_team_payload, encode_frame, encode_team_frame, DeviceId, EndpointAddr,
    PlatformKind, TeamCircleId, TeamWireMessage, TransportTier, WireMessage, MAX_FRAME_SIZE,
    MDNS_SERVICE_TYPE, PROTOCOL_VERSION, UNISYNC_ALPN,
};
pub use unisync_protocol::{TEAM_DISPATCH_ALPN, TEAM_JOIN_ALPN, TEAM_NEARBY_JOIN_ALPN};
use zeroize::Zeroizing;

/// ALPN for unpaired devices performing RFC 9382 SPAKE2 pairing over encrypted QUIC.
pub const UNISYNC_PAIR_ALPN: &[u8] = b"/unisync/pair/1";
/// Nearby pairing in which both devices approve after comparing a committed code.
pub(crate) const NEARBY_PAIR_ALPN: &[u8] = b"/unisync/pair/nearby/2";
/// Nearby pairing up to v0.12, still answered so the other device can be told to update.
pub(crate) const NEARBY_PAIR_V1_ALPN: &[u8] = b"/unisync/pair/nearby/1";
/// Frame limit while the other device has not been authenticated or approved.
pub(crate) const MAX_UNPAIRED_FRAME_SIZE: usize = 64 * 1024;

/// QUIC application error code sent when a non-Personal peer attempts `/unisync/sync/1`.
pub const QUIC_ERR_UNTRUSTED_PERSONAL_PEER: u32 = 4001;
/// QUIC application error code sent when a non-Team or revoked peer attempts `/unisync/team/1`.
pub const QUIC_ERR_UNTRUSTED_TEAM_PEER: u32 = 4003;

/// Default UDP/QUIC listen port (falls back to OS ephemeral port if occupied).
pub const DEFAULT_QUIC_PORT: u16 = 14129;

/// Standard ASN.1 DER prefix of an Ed25519 SubjectPublicKeyInfo (12 bytes) before the 32-byte key.
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// Standard ASN.1 DER prefix for PKCS#8 v1 Ed25519 private key (16 bytes) before the 32-byte seed.
const ED25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("TLS / certificate error: {0}")]
    Tls(String),
    #[error("QUIC transport error: {0}")]
    Quic(String),
    #[error("Team dispatch was cancelled or expired at the sender")]
    TeamDispatchClosed,
    #[error("mDNS error: {0}")]
    Mdns(String),
    #[error("protocol error: {0}")]
    Protocol(#[from] unisync_protocol::ProtocolError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("peer {0} is not a trusted member of the active circle")]
    UntrustedPeer(DeviceId),
    #[error("peer {0} is not a trusted member of an authorized team circle")]
    UntrustedTeamPeer(DeviceId),
}

/// Discovered peer announcement from mDNS LAN / Mesh VPN discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub device_id: DeviceId,
    pub device_name: String,
    pub platform: PlatformKind,
    pub iroh_node_id: Option<String>,
    pub endpoints: Vec<EndpointAddr>,
    pub protocol_version: u32,
    pub supports_nearby_pairing: bool,
}

/// Enumerates local network interfaces and ranks them strictly by UniSync's 4-tier priority:
/// Tier 1 (`Lan`: physical Ethernet/Wi-Fi) -> Tier 2 (`MeshVpn`: Tailscale 100.64/10, WireGuard, ZeroTier).
pub fn enumerate_ranked_endpoints(port: u16) -> Vec<EndpointAddr> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let now = now_unix_ms();
    let mut out = Vec::new();

    for iface in ifaces {
        if iface.is_loopback() {
            continue;
        }
        let name_lower = iface.name.to_lowercase();
        // Skip common container / VM virtual bridge interfaces unless they are mesh VPNs
        let is_mesh_name = name_lower.contains("tailscale")
            || name_lower.starts_with("wg")
            || name_lower.contains("wireguard")
            || name_lower.starts_with("zt")
            || name_lower.contains("zerotier");

        if !is_mesh_name
            && (name_lower.starts_with("docker")
                || name_lower.starts_with("br-")
                || name_lower.starts_with("veth")
                || name_lower.contains("wsl")
                || name_lower.contains("virtualbox")
                || name_lower.contains("vmware")
                || name_lower.contains("hyper-v"))
        {
            continue;
        }

        let (ip, prefix_len, tier) = match iface.addr {
            if_addrs::IfAddr::V4(v4) => {
                let ip = v4.ip;
                if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
                    continue;
                }
                let prefix = u32::from(v4.netmask).count_ones() as u8;
                let tier = classify_ipv4(ip, is_mesh_name);
                (IpAddr::V4(ip), prefix, tier)
            }
            if_addrs::IfAddr::V6(v6) => {
                let ip = v6.ip;
                if ip.is_loopback() || ip.is_unspecified() || is_ipv6_link_local(ip) {
                    continue;
                }
                let prefix = u128::from(v6.netmask).count_ones() as u8;
                let tier = classify_ipv6(ip, is_mesh_name);
                (IpAddr::V6(ip), prefix, tier)
            }
        };

        out.push(EndpointAddr {
            ip: ip.to_string(),
            port,
            prefix_len,
            tier,
            interface_name: Some(iface.name),
            last_seen_ms: now,
        });
    }

    out.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.ip.contains(':').cmp(&b.ip.contains(':')))
            .then_with(|| a.ip.cmp(&b.ip))
    });
    out.dedup_by(|a, b| a.ip == b.ip && a.port == b.port);
    out
}

fn classify_ipv4(ip: Ipv4Addr, is_mesh_name: bool) -> TransportTier {
    let octets = ip.octets();
    // Tailscale CGNAT space 100.64.0.0/10
    let is_tailscale_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
    if is_tailscale_cgnat || is_mesh_name {
        TransportTier::MeshVpn
    } else {
        TransportTier::Lan
    }
}

fn classify_ipv6(ip: Ipv6Addr, is_mesh_name: bool) -> TransportTier {
    let segs = ip.segments();
    // Tailscale ULA prefix fd7a:115c:a1e0::/48
    let is_tailscale_v6 = segs[0] == 0xfd7a && segs[1] == 0x115c && segs[2] == 0xa1e0;
    if is_tailscale_v6 || is_mesh_name {
        TransportTier::MeshVpn
    } else {
        TransportTier::Lan
    }
}

fn is_ipv6_link_local(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

/// Checks whether two IPv4 endpoints belong to the same subnet (used for cross-subnet relay hop logic).
pub fn same_ipv4_subnet(a: &EndpointAddr, b: &EndpointAddr) -> bool {
    let (Ok(IpAddr::V4(ip_a)), Ok(IpAddr::V4(ip_b))) = (a.ip.parse::<IpAddr>(), b.ip.parse::<IpAddr>())
    else {
        return false;
    };
    let prefix = a.prefix_len.min(b.prefix_len).min(32);
    if prefix == 0 {
        return false;
    }
    let mask = !0u32 << (32 - prefix);
    (u32::from(ip_a) & mask) == (u32::from(ip_b) & mask)
}

/// Builds a self-signed X.509 v3 certificate directly from the device's long-term `Ed25519` key.
pub fn build_identity_cert(
    identity: &DeviceIdentity,
) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), NetworkError> {
    let mut pkcs8 = Zeroizing::new(Vec::with_capacity(48));
    pkcs8.extend_from_slice(&ED25519_PKCS8_PREFIX);
    pkcs8.extend_from_slice(&identity.ed25519_secret_bytes());

    let key_der = PrivatePkcs8KeyDer::from(pkcs8.as_slice().to_vec());
    let key_pair = KeyPair::from_pkcs8_der_and_sign_algo(&key_der, &PKCS_ED25519)
        .map_err(|e| NetworkError::Tls(e.to_string()))?;

    let mut params = CertificateParams::new(vec![format!("{}.unisync.local", identity.device_id())])
        .map_err(|e| NetworkError::Tls(e.to_string()))?;
    let mut dn = DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, identity.device_id().to_hex());
    params.distinguished_name = dn;

    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| NetworkError::Tls(e.to_string()))?;
    let cert_der = CertificateDer::from(cert.der().to_vec());
    let priv_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8.as_slice().to_vec()));
    Ok((cert_der, priv_der))
}

/// Extracts the 32-byte Ed25519 public key from a peer's X.509 DER certificate.
pub fn extract_ed25519_pub_from_cert(cert: &CertificateDer<'_>) -> Option<[u8; 32]> {
    let parsed = webpki::EndEntityCert::try_from(cert).ok()?;
    let spki = parsed.subject_public_key_info();
    spki.as_ref().strip_prefix(&ED25519_SPKI_PREFIX)?.try_into().ok()
}

/// Custom TLS 1.3 verifier that pins peers directly to the active `CircleManager`'s
/// Ed25519 public keys (or permits ephemeral certs strictly during the SPAKE2 pairing handshake).
#[derive(Debug)]
struct CircleCertVerifier {
    circle: Arc<RwLock<Option<CircleManager>>>,
    allow_unpaired_for_pake: bool,
    expected_peer_ed25519: Option<[u8; 32]>,
}

impl CircleCertVerifier {
    fn check_peer_cert(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        let Some(pub_key) = extract_ed25519_pub_from_cert(cert) else {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        };
        if let Some(expected) = self.expected_peer_ed25519 {
            return if pub_key == expected {
                Ok(())
            } else {
                Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::UnknownIssuer,
                ))
            };
        }
        if self.allow_unpaired_for_pake {
            return Ok(());
        }
        let guard = self.circle.read().expect("circle lock");
        match guard.as_ref() {
            Some(c) if c.find_member_by_ed25519(&pub_key).is_some() => Ok(()),
            _ => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            )),
        }
    }
}

impl ServerCertVerifier for CircleCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check_peer_cert(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ClientCertVerifier for CircleCertVerifier {
    fn root_hint_subjects(&self) -> &[RustlsDn] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check_peer_cert(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Custom TLS 1.3 verifier pinned strictly to [`TeamCircleRegistry`] for `/unisync/team/*` ALPNs.
///
/// Crucially, `TeamPeerVerifier` NEVER consults the Personal [`CircleManager`]: a Personal-only
/// peer is cryptographically rejected on `/unisync/team/1`, and a Team peer revoked from Circle A
/// fails verification for Circle A while remaining authorized for Circle B.
#[derive(Debug, Clone)]
pub struct TeamPeerVerifier {
    team_circles: Arc<RwLock<TeamCircleRegistry>>,
    team_circle_id: Option<TeamCircleId>,
    allow_unpaired_for_join: bool,
    expected_peer_ed25519: Option<[u8; 32]>,
}

impl TeamPeerVerifier {
    /// Pins a peer strictly to an active, non-dissolved member of `team_circle_id`.
    pub fn for_circle(
        team_circles: Arc<RwLock<TeamCircleRegistry>>,
        team_circle_id: TeamCircleId,
        expected_peer_ed25519: Option<[u8; 32]>,
    ) -> Self {
        Self {
            team_circles,
            team_circle_id: Some(team_circle_id),
            allow_unpaired_for_join: false,
            expected_peer_ed25519,
        }
    }

    /// Pins a peer to any active, non-dissolved Team Circle in `team_circles`.
    pub fn for_any_circle(
        team_circles: Arc<RwLock<TeamCircleRegistry>>,
        expected_peer_ed25519: Option<[u8; 32]>,
    ) -> Self {
        Self {
            team_circles,
            team_circle_id: None,
            allow_unpaired_for_join: false,
            expected_peer_ed25519,
        }
    }

    /// Permits ephemeral Ed25519 certs strictly for `/unisync/team/join/1` (SPAKE2) or
    /// `/unisync/team/nearby/1` (Nearby Host Approval).
    pub fn for_join(team_circles: Arc<RwLock<TeamCircleRegistry>>) -> Self {
        Self {
            team_circles,
            team_circle_id: None,
            allow_unpaired_for_join: true,
            expected_peer_ed25519: None,
        }
    }

    fn check_peer_cert(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        let Some(pub_key) = extract_ed25519_pub_from_cert(cert) else {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        };
        if self.allow_unpaired_for_join {
            return Ok(());
        }
        if let Some(expected) = self.expected_peer_ed25519 {
            if pub_key != expected {
                return Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::UnknownIssuer,
                ));
            }
        }
        let guard = self.team_circles.read().expect("team_circles lock");
        let authorized = match self.team_circle_id {
            Some(tid) => guard.verify_peer_for_circle(tid, &pub_key).is_some(),
            None => guard.verify_any_circle_peer(&pub_key).is_some(),
        };
        if authorized {
            Ok(())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
    }
}

impl ServerCertVerifier for TeamPeerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check_peer_cert(end_entity)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ClientCertVerifier for TeamPeerVerifier {
    fn root_hint_subjects(&self) -> &[RustlsDn] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check_peer_cert(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Incoming QUIC connection authenticated and quarantined strictly by its negotiated ALPN.
#[derive(Debug)]
pub enum IncomingConnection {
    /// Authenticated Personal Circle peer on `/unisync/sync/1` (verified against `CircleManager`).
    PersonalSync {
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    },
    /// Unpaired peer initiating Personal SPAKE2 pairing on `/unisync/pair/1`.
    PersonalPair {
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    },
    /// Unpaired peer initiating Personal Nearby pairing on `/unisync/pair/nearby/1`.
    PersonalNearbyPair {
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    },
    /// Authenticated Team Circle peer on `/unisync/team/1` (verified against `TeamCircleRegistry`).
    TeamDispatch {
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
        authorized_circles: Vec<TeamCircleId>,
    },
    /// Peer initiating Team SPAKE2 Room Code / QR join on `/unisync/team/join/1`.
    TeamJoin {
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    },
    /// Peer initiating Team Nearby Host Approval join on `/unisync/team/nearby/1`.
    TeamNearbyJoin {
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    },
}

/// Direct QUIC (TLS 1.3 mTLS) transport for Tier 1 (LAN) and Tier 2 (Tailscale / WireGuard / ZeroTier).
pub struct QuicTransport {
    endpoint: Endpoint,
    local_addr: SocketAddr,
    identity: DeviceIdentity,
    circle: Arc<RwLock<Option<CircleManager>>>,
    team_circles: Arc<RwLock<TeamCircleRegistry>>,
}

fn direct_transport_config() -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config.keep_alive_interval(Some(std::time::Duration::from_secs(5)));
    config.max_idle_timeout(Some(quinn::IdleTimeout::from(quinn::VarInt::from_u32(30_000))));
    config.max_concurrent_bidi_streams(quinn::VarInt::from_u32(256));
    Arc::new(config)
}

fn fresh_client_bind(mut local: SocketAddr, peer: SocketAddr) -> SocketAddr {
    // A wildcard listener can be dual-stack. A single outgoing socket needs
    // only the destination's address family. Keep explicit interface bindings.
    if local.ip().is_unspecified() && peer.is_ipv4() {
        return SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
    }
    local.set_port(0);
    local
}

impl QuicTransport {
    /// Binds a QUIC server+client endpoint using the device's Ed25519 identity cert.
    /// Accepts Personal ALPNs (`/unisync/sync/1`, `/unisync/pair/1`, `/unisync/pair/nearby/2`)
    /// and isolated Team ALPNs (`/unisync/team/1`, `/unisync/team/join/1`, `/unisync/team/nearby/1`).
    pub fn bind(
        bind_addr: SocketAddr,
        identity: DeviceIdentity,
        circle: Arc<RwLock<Option<CircleManager>>>,
    ) -> Result<Self, NetworkError> {
        Self::bind_with_teams(
            bind_addr,
            identity,
            circle,
            Arc::new(RwLock::new(TeamCircleRegistry::new())),
        )
    }

    /// Binds a QUIC server+client endpoint with both the Personal `CircleManager` and
    /// cryptographically isolated `TeamCircleRegistry`.
    pub fn bind_with_teams(
        bind_addr: SocketAddr,
        identity: DeviceIdentity,
        circle: Arc<RwLock<Option<CircleManager>>>,
        team_circles: Arc<RwLock<TeamCircleRegistry>>,
    ) -> Result<Self, NetworkError> {
        let _ = default_provider().install_default();
        let (cert, key) = build_identity_cert(&identity)?;

        // Server accepts client certs (validated by Ed25519 possession in TLS 1.3; circle trust
        // is strictly quarantined per-ALPN: `/unisync/sync/1` requires Personal Circle membership,
        // `/unisync/team/1` requires active Team Circle membership, while pairing/join ALPNs gate
        // trust on SPAKE2 or Nearby Host Approval).
        let client_verifier = Arc::new(CircleCertVerifier {
            circle: circle.clone(),
            allow_unpaired_for_pake: true,
            expected_peer_ed25519: None,
        });

        let mut server_tls = rustls::ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| NetworkError::Tls(e.to_string()))?
            .with_client_cert_verifier(client_verifier)
            .with_single_cert(vec![cert], key)
            .map_err(|e| NetworkError::Tls(e.to_string()))?;
        server_tls.alpn_protocols = vec![
            UNISYNC_ALPN.to_vec(),
            UNISYNC_PAIR_ALPN.to_vec(),
            NEARBY_PAIR_ALPN.to_vec(),
            NEARBY_PAIR_V1_ALPN.to_vec(),
            TEAM_DISPATCH_ALPN.to_vec(),
            TEAM_JOIN_ALPN.to_vec(),
            TEAM_NEARBY_JOIN_ALPN.to_vec(),
        ];

        let quic_server_crypto = quinn::crypto::rustls::QuicServerConfig::try_from(server_tls)
            .map_err(|e| NetworkError::Tls(e.to_string()))?;
        let mut server_cfg = ServerConfig::with_crypto(Arc::new(quic_server_crypto));
        server_cfg.transport_config(direct_transport_config());

        let endpoint = if bind_addr.ip().is_unspecified() {
            let dual_stack = || -> Result<Endpoint, std::io::Error> {
                let socket = socket2::Socket::new(socket2::Domain::IPV6, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
                socket.set_only_v6(false)?;
                socket.bind(&SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), bind_addr.port()).into())?;
                Endpoint::new(Default::default(), Some(server_cfg.clone()), socket.into(), Arc::new(quinn::TokioRuntime))
            };
            dual_stack().or_else(|_| Endpoint::server(server_cfg, bind_addr))?
        } else {
            Endpoint::server(server_cfg, bind_addr)?
        };
        let local_addr = endpoint
            .local_addr()
            .map_err(|e| NetworkError::Quic(e.to_string()))?;

        Ok(Self {
            endpoint,
            local_addr,
            identity,
            circle,
            team_circles,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn team_circles(&self) -> &Arc<RwLock<TeamCircleRegistry>> {
        &self.team_circles
    }

    /// Dials a trusted Personal Circle peer pinned strictly to `expected_peer_ed25519` over `/unisync/sync/1`.
    pub async fn connect_trusted_peer(
        &self,
        addr: SocketAddr,
        expected_peer_ed25519: [u8; 32],
    ) -> Result<quinn::Connection, NetworkError> {
        self.dial_trusted_peer(&self.endpoint, addr, expected_peer_ed25519).await
    }

    /// A stalled UDP mapping can outlive the QUIC connection. Try a client-only
    /// socket on the same interface without rebinding the shared listener.
    pub(crate) async fn reconnect_from_fresh_port(
        &self,
        addr: SocketAddr,
        expected_peer_ed25519: [u8; 32],
    ) -> Result<quinn::Connection, NetworkError> {
        let endpoint = Endpoint::client(fresh_client_bind(self.local_addr, addr))?;
        self.dial_trusted_peer(&endpoint, addr, expected_peer_ed25519).await
    }

    async fn dial_trusted_peer(
        &self,
        endpoint: &Endpoint,
        addr: SocketAddr,
        expected_peer_ed25519: [u8; 32],
    ) -> Result<quinn::Connection, NetworkError> {
        let client_cfg = self.build_client_config(vec![UNISYNC_ALPN.to_vec()], false, Some(expected_peer_ed25519))?;
        let conn = endpoint
            .connect_with(client_cfg, addr, "unisync.local")
            .map_err(|e| NetworkError::Quic(e.to_string()))?
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        Ok(conn)
    }

    /// Dials an unpaired peer specifically for the encrypted SPAKE2 pairing handshake (`/unisync/pair/1`).
    pub async fn connect_for_pairing(
        &self,
        addr: SocketAddr,
    ) -> Result<quinn::Connection, NetworkError> {
        let client_cfg = self.build_client_config(vec![UNISYNC_PAIR_ALPN.to_vec()], true, None)?;
        let conn = self
            .endpoint
            .connect_with(client_cfg, addr, "unisync.local")
            .map_err(|e| NetworkError::Quic(e.to_string()))?
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        Ok(conn)
    }

    pub(crate) async fn connect_for_nearby_pairing(
        &self,
        addr: SocketAddr,
    ) -> Result<quinn::Connection, NetworkError> {
        self.connect_with_alpn(addr, NEARBY_PAIR_ALPN).await
    }

    pub(crate) async fn connect_with_alpn(
        &self,
        addr: SocketAddr,
        alpn: &[u8],
    ) -> Result<quinn::Connection, NetworkError> {
        let cfg = self.build_client_config(vec![alpn.to_vec()], true, None)?;
        self.endpoint
            .connect_with(cfg, addr, "unisync.local")
            .map_err(|e| NetworkError::Quic(e.to_string()))?
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))
    }

    /// Dials an authenticated Team Circle peer over `/unisync/team/1`, pinned strictly via
    /// [`TeamPeerVerifier`] to `team_circle_id` and `expected_peer_ed25519`.
    /// Personal-only peers (or peers revoked from `team_circle_id`) fail TLS 1.3 verification.
    pub async fn connect_team_peer(
        &self,
        addr: SocketAddr,
        team_circle_id: TeamCircleId,
        expected_peer_ed25519: [u8; 32],
    ) -> Result<quinn::Connection, NetworkError> {
        let verifier = Arc::new(TeamPeerVerifier::for_circle(
            self.team_circles.clone(),
            team_circle_id,
            Some(expected_peer_ed25519),
        ));
        let client_cfg = self.build_team_client_config(vec![TEAM_DISPATCH_ALPN.to_vec()], verifier)?;
        self.endpoint
            .connect_with(client_cfg, addr, "unisync.local")
            .map_err(|e| NetworkError::Quic(e.to_string()))?
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))
    }

    /// Dials a Team Host over `/unisync/team/join/1` for SPAKE2 Room Code / QR joining.
    pub async fn connect_team_join(
        &self,
        addr: SocketAddr,
    ) -> Result<quinn::Connection, NetworkError> {
        let verifier = Arc::new(TeamPeerVerifier::for_join(self.team_circles.clone()));
        let client_cfg = self.build_team_client_config(vec![TEAM_JOIN_ALPN.to_vec()], verifier)?;
        self.endpoint
            .connect_with(client_cfg, addr, "unisync.local")
            .map_err(|e| NetworkError::Quic(e.to_string()))?
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))
    }

    /// Dials a Team Host over `/unisync/team/nearby/1` for LAN-only Nearby Host Approval.
    pub async fn connect_team_nearby(
        &self,
        addr: SocketAddr,
    ) -> Result<quinn::Connection, NetworkError> {
        let verifier = Arc::new(TeamPeerVerifier::for_join(self.team_circles.clone()));
        let client_cfg =
            self.build_team_client_config(vec![TEAM_NEARBY_JOIN_ALPN.to_vec()], verifier)?;
        self.endpoint
            .connect_with(client_cfg, addr, "unisync.local")
            .map_err(|e| NetworkError::Quic(e.to_string()))?
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))
    }

    /// Verifies that `peer_ed25519` is currently an active, non-dissolved member of `team_circle_id`.
    pub fn verify_team_peer_for_circle(
        &self,
        team_circle_id: TeamCircleId,
        peer_ed25519: &[u8; 32],
    ) -> Result<DeviceId, NetworkError> {
        let guard = self.team_circles.read().expect("team_circles lock");
        guard
            .verify_peer_for_circle(team_circle_id, peer_ed25519)
            .ok_or_else(|| NetworkError::UntrustedTeamPeer(DeviceId::from_ed25519_pub(peer_ed25519)))
    }

    /// Classifies an accepted QUIC connection by negotiated ALPN and enforces strict Personal-vs-Team
    /// trust quarantine BEFORE any application stream is handled:
    /// - `/unisync/sync/1` checks ONLY `self.circle` (Personal `CircleManager`).
    /// - `/unisync/team/1` checks ONLY `self.team_circles` (`TeamCircleRegistry`).
    ///
    /// Unauthorized connections are closed immediately with `QUIC_ERR_UNTRUSTED_PERSONAL_PEER` (4001)
    /// or `QUIC_ERR_UNTRUSTED_TEAM_PEER` (4003).
    pub fn classify_and_authorize_incoming(
        &self,
        conn: quinn::Connection,
    ) -> Result<IncomingConnection, NetworkError> {
        let alpn = Self::negotiated_alpn(&conn);
        let Some((peer_ed25519, peer_id)) = Self::peer_identity_from_connection(&conn) else {
            conn.close(3u32.into(), b"missing peer cert");
            return Err(NetworkError::Tls("missing peer Ed25519 certificate".into()));
        };

        match alpn.as_deref() {
            Some(UNISYNC_ALPN) => {
                let authorized = self
                    .circle
                    .read()
                    .expect("circle lock")
                    .as_ref()
                    .is_some_and(|c| c.find_member_by_ed25519(&peer_ed25519).is_some());
                if !authorized {
                    conn.close(
                        QUIC_ERR_UNTRUSTED_PERSONAL_PEER.into(),
                        b"untrusted personal peer",
                    );
                    return Err(NetworkError::UntrustedPeer(peer_id));
                }
                Ok(IncomingConnection::PersonalSync {
                    conn,
                    peer_ed25519,
                    peer_id,
                })
            }
            Some(UNISYNC_PAIR_ALPN) => Ok(IncomingConnection::PersonalPair {
                conn,
                peer_ed25519,
                peer_id,
            }),
            Some(NEARBY_PAIR_ALPN | NEARBY_PAIR_V1_ALPN) => Ok(IncomingConnection::PersonalNearbyPair {
                conn,
                peer_ed25519,
                peer_id,
            }),
            Some(TEAM_DISPATCH_ALPN) => {
                let authorized_circles = self
                    .team_circles
                    .read()
                    .expect("team_circles lock")
                    .circles_for_peer(&peer_ed25519);
                if authorized_circles.is_empty() {
                    conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"untrusted team peer");
                    return Err(NetworkError::UntrustedTeamPeer(peer_id));
                }
                Ok(IncomingConnection::TeamDispatch {
                    conn,
                    peer_ed25519,
                    peer_id,
                    authorized_circles,
                })
            }
            Some(TEAM_JOIN_ALPN) => Ok(IncomingConnection::TeamJoin {
                conn,
                peer_ed25519,
                peer_id,
            }),
            Some(TEAM_NEARBY_JOIN_ALPN) => Ok(IncomingConnection::TeamNearbyJoin {
                conn,
                peer_ed25519,
                peer_id,
            }),
            _ => {
                conn.close(2u32.into(), b"unknown alpn");
                Err(NetworkError::Tls("unknown or missing ALPN protocol".into()))
            }
        }
    }

    /// Accepts the next incoming QUIC connection and runs ALPN-scoped authorization via
    /// [`Self::classify_and_authorize_incoming`].
    pub async fn accept_authorized(&self) -> Result<Option<IncomingConnection>, NetworkError> {
        let Some(incoming) = self.endpoint.accept().await else {
            return Ok(None);
        };
        let conn = incoming
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        self.classify_and_authorize_incoming(conn).map(Some)
    }

    /// Returns the negotiated TLS 1.3 ALPN protocol bytes for a live QUIC connection.
    pub fn negotiated_alpn(conn: &quinn::Connection) -> Option<Vec<u8>> {
        conn.handshake_data()
            .and_then(|d| d.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
            .and_then(|h| h.protocol)
    }

    /// Exports 8 bytes of TLS 1.3 keying material (RFC 5705) bound to `team_circle_id`
    /// for deriving the 6-digit SAS + 4-tile Visual Verification Motif on `/unisync/team/nearby/1`.
    pub fn export_team_nearby_ekm(
        conn: &quinn::Connection,
        team_circle_id: TeamCircleId,
    ) -> Result<[u8; 8], NetworkError> {
        let mut out = [0u8; 8];
        conn.export_keying_material(&mut out, TEAM_NEARBY_EKM_LABEL, &team_circle_id.0)
            .map_err(|_| NetworkError::Tls("failed to export TLS keying material".into()))?;
        Ok(out)
    }

    fn build_client_config(
        &self,
        alpn: Vec<Vec<u8>>,
        allow_unpaired: bool,
        expected_peer_ed25519: Option<[u8; 32]>,
    ) -> Result<ClientConfig, NetworkError> {
        let (cert, key) = build_identity_cert(&self.identity)?;
        let verifier = Arc::new(CircleCertVerifier {
            circle: self.circle.clone(),
            allow_unpaired_for_pake: allow_unpaired,
            expected_peer_ed25519,
        });
        self.build_tls_client_config(alpn, verifier, cert, key)
    }

    fn build_team_client_config(
        &self,
        alpn: Vec<Vec<u8>>,
        verifier: Arc<TeamPeerVerifier>,
    ) -> Result<ClientConfig, NetworkError> {
        let (cert, key) = build_identity_cert(&self.identity)?;
        self.build_tls_client_config(alpn, verifier, cert, key)
    }

    fn build_tls_client_config(
        &self,
        alpn: Vec<Vec<u8>>,
        verifier: Arc<dyn ServerCertVerifier>,
        cert: CertificateDer<'static>,
        key: PrivateKeyDer<'static>,
    ) -> Result<ClientConfig, NetworkError> {
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| NetworkError::Tls(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(vec![cert], key)
            .map_err(|e| NetworkError::Tls(e.to_string()))?;
        tls.alpn_protocols = alpn;
        let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
            .map_err(|e| NetworkError::Tls(e.to_string()))?;
        let mut cfg = ClientConfig::new(Arc::new(quic_crypto));
        cfg.transport_config(direct_transport_config());
        Ok(cfg)
    }

    /// Extracts the authenticated peer's `Ed25519` public key & `DeviceId` from a live QUIC connection.
    pub fn peer_identity_from_connection(conn: &quinn::Connection) -> Option<([u8; 32], DeviceId)> {
        let identity = conn.peer_identity()?;
        let certs = identity.downcast_ref::<Vec<CertificateDer<'static>>>()?;
        let first = certs.first()?;
        let pub_key = extract_ed25519_pub_from_cert(first)?;
        Some((pub_key, DeviceId::from_ed25519_pub(&pub_key)))
    }
}

/// Frames at or above this byte threshold offload CBOR encode/decode to Tokio's blocking pool
/// so large `PullBlobChunk` (up to 1 MiB) or inline-media frames never monopolize async worker
/// threads and starve urgent OTPs, clips, heartbeats, or QUIC stream acceptance.
pub(crate) const CBOR_BLOCKING_OFFLOAD_BYTES: usize = 32 * 1024;

pub(crate) fn is_heavy_wire_message(msg: &WireMessage) -> bool {
    match msg {
        WireMessage::PullBlobChunk { data, .. } => data.len() >= CBOR_BLOCKING_OFFLOAD_BYTES,
        WireMessage::PushPaste(rec) => {
            rec.representations
                .iter()
                .filter_map(|r| r.inline_data.as_ref().map(Vec::len))
                .sum::<usize>()
                >= CBOR_BLOCKING_OFFLOAD_BYTES
        }
        WireMessage::ReplicaPush { state, .. } => {
            state
                .base
                .representations
                .iter()
                .filter_map(|r| r.inline_data.as_ref().map(Vec::len))
                .sum::<usize>()
                >= CBOR_BLOCKING_OFFLOAD_BYTES
        }
        WireMessage::CircleSyncResponse { epochs, .. } => epochs.len() >= 16,
        _ => false,
    }
}

fn is_heavy_team_wire_message(msg: &TeamWireMessage) -> bool {
    match msg {
        TeamWireMessage::TeamDispatchInlineBatch { payloads, .. } => {
            payloads
                .iter()
                .flat_map(|p| p.representations.iter())
                .filter_map(|r| r.inline_data.as_ref().map(Vec::len))
                .sum::<usize>()
                >= CBOR_BLOCKING_OFFLOAD_BYTES
        }
        TeamWireMessage::TeamDispatchOffer { items, .. } => {
            items
                .iter()
                .filter_map(|i| i.thumbnail_bytes.as_ref().map(Vec::len))
                .sum::<usize>()
                >= CBOR_BLOCKING_OFFLOAD_BYTES
        }
        TeamWireMessage::TeamEpochSyncResponse { epochs, .. } => epochs.len() >= 16,
        _ => false,
    }
}

/// Writes a length-prefixed CBOR `WireMessage` onto a QUIC `SendStream`.
pub async fn write_wire_message(
    send: &mut SendStream,
    msg: &WireMessage,
) -> Result<(), NetworkError> {
    let framed = if is_heavy_wire_message(msg) {
        let owned = msg.clone();
        tokio::task::spawn_blocking(move || encode_frame(&owned))
            .await
            .map_err(|e| NetworkError::Quic(format!("wire encode worker failed: {e}")))??
    } else {
        encode_frame(msg)?
    };
    send.write_all(&framed)
        .await
        .map_err(|e| NetworkError::Quic(e.to_string()))?;
    Ok(())
}

/// Reads a single length-prefixed CBOR `WireMessage` from a QUIC `RecvStream`.
pub async fn read_wire_message(recv: &mut RecvStream) -> Result<Option<WireMessage>, NetworkError> {
    read_wire_message_within(recv, MAX_FRAME_SIZE).await
}

/// Whether a dial failed because the other device does not speak the requested protocol version
/// (TLS alert 120, `no_application_protocol`).
pub(crate) fn is_unsupported_protocol(error: &NetworkError) -> bool {
    matches!(error, NetworkError::Quic(reason) if reason.contains("error 120"))
}

/// [`read_wire_message`] with a lower limit, for peers that are not trusted yet.
pub(crate) async fn read_wire_message_within(
    recv: &mut RecvStream,
    max: usize,
) -> Result<Option<WireMessage>, NetworkError> {
    let mut len_buf = [0u8; 4];
    match recv.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(NetworkError::Quic(e.to_string())),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > max {
        return Err(NetworkError::Protocol(
            unisync_protocol::ProtocolError::FrameTooLarge {
                size: len,
                max,
            },
        ));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| NetworkError::Quic(e.to_string()))?;
    let decoded = if payload.len() >= CBOR_BLOCKING_OFFLOAD_BYTES {
        tokio::task::spawn_blocking(move || decode_payload(&payload))
            .await
            .map_err(|e| NetworkError::Quic(format!("wire decode worker failed: {e}")))??
    } else {
        decode_payload(&payload)?
    };
    Ok(Some(decoded))
}

/// Writes a length-prefixed CBOR [`TeamWireMessage`] onto a `/unisync/team/*` QUIC `SendStream`.
pub async fn write_team_wire_message(
    send: &mut SendStream,
    msg: &TeamWireMessage,
) -> Result<(), NetworkError> {
    let framed = if is_heavy_team_wire_message(msg) {
        let owned = msg.clone();
        tokio::task::spawn_blocking(move || encode_team_frame(&owned))
            .await
            .map_err(|e| NetworkError::Quic(format!("team wire encode worker failed: {e}")))??
    } else {
        encode_team_frame(msg)?
    };
    send.write_all(&framed)
        .await
        .map_err(|e| NetworkError::Quic(e.to_string()))?;
    Ok(())
}

/// Reads a single length-prefixed CBOR [`TeamWireMessage`] from a `/unisync/team/*` QUIC `RecvStream`.
pub async fn read_team_wire_message(
    recv: &mut RecvStream,
) -> Result<Option<TeamWireMessage>, NetworkError> {
    read_team_frame_with(recv, |payload| Ok(decode_team_payload(payload)?)).await
}

/// Keep synchronous work that must be ordered with decoding on the same
/// worker. No callback or lock is held while waiting for network bytes.
pub(crate) async fn read_team_frame_with<T: Send + 'static>(
    recv: &mut RecvStream,
    decode: impl FnOnce(&[u8]) -> Result<T, NetworkError> + Send + 'static,
) -> Result<Option<T>, NetworkError> {
    let mut len_buf = [0u8; 4];
    match recv.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(NetworkError::Quic(e.to_string())),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(NetworkError::Protocol(
            unisync_protocol::ProtocolError::FrameTooLarge {
                size: len,
                max: MAX_FRAME_SIZE,
            },
        ));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| NetworkError::Quic(e.to_string()))?;
    let decoded = if payload.len() >= CBOR_BLOCKING_OFFLOAD_BYTES {
        tokio::task::spawn_blocking(move || decode(&payload))
            .await
            .map_err(|e| NetworkError::Quic(format!("team wire decode worker failed: {e}")))??
    } else {
        decode(&payload)?
    };
    Ok(Some(decoded))
}

/// Tier 1 LAN / mDNS advertiser and browser (`_unisync._tcp.local.`).
pub struct MdnsDiscovery {
    daemon: ServiceDaemon,
    fullname: String,
    peer_fullnames: Arc<std::sync::Mutex<HashMap<DeviceId, String>>>,
}

pub enum DiscoveryUpdate {
    Resolved(DiscoveredPeer),
    Removed(DeviceId),
}

/// Case-insensitive mDNS service-instance tracker mapping DNS fullnames to `DeviceId`s.
#[derive(Default)]
struct MdnsInstanceIndex {
    by_instance: HashMap<String, DeviceId>,
    latest_fullname: HashMap<DeviceId, String>,
}

impl MdnsInstanceIndex {
    fn record(&mut self, fullname: &str, peer_id: DeviceId) {
        self.by_instance
            .insert(fullname.to_ascii_lowercase(), peer_id);
        self.latest_fullname.insert(peer_id, fullname.to_owned());
    }

    /// Removes `fullname` (case-insensitively) and returns `Some(peer_id)` only when no
    /// other active service instance for the same `DeviceId` remains registered.
    fn remove(&mut self, fullname: &str) -> Option<DeviceId> {
        let key = fullname.to_ascii_lowercase();
        let peer_id = self.by_instance.remove(&key)?;
        if self.by_instance.values().any(|&other| other == peer_id) {
            if self
                .latest_fullname
                .get(&peer_id)
                .is_some_and(|stored| stored.eq_ignore_ascii_case(fullname))
            {
                if let Some((remaining, _)) = self
                    .by_instance
                    .iter()
                    .find(|(_, &other)| other == peer_id)
                {
                    self.latest_fullname.insert(peer_id, remaining.clone());
                }
            }
            return None;
        }
        self.latest_fullname.remove(&peer_id);
        Some(peer_id)
    }
}

impl MdnsDiscovery {
    pub fn start(
        device_id: DeviceId,
        device_name: &str,
        platform: PlatformKind,
        bound: SocketAddr,
        iroh_node_id: Option<&str>,
    ) -> Result<(Self, mpsc::Receiver<DiscoveryUpdate>), NetworkError> {
        let daemon = ServiceDaemon::new().map_err(|e| NetworkError::Mdns(e.to_string()))?;
        if bound.is_ipv4() {
            daemon.disable_interface(mdns_sd::IfKind::IPv6).map_err(|e| NetworkError::Mdns(e.to_string()))?;
        }
        let instance_name = format!("unisync-{}", &device_id.to_hex()[..12]);
        let host_name = format!("{instance_name}.local.");

        let mut props = HashMap::new();
        props.insert("v".to_string(), PROTOCOL_VERSION.to_string());
        props.insert("id".to_string(), device_id.to_hex());
        props.insert("name".to_string(), device_name.to_string());
        props.insert("os".to_string(), (platform as u8).to_string());
        props.insert("nearby-pair".to_string(), "1".to_string());
        if let Some(node_id) = iroh_node_id {
            props.insert("iroh".to_string(), node_id.to_string());
        }

        let bound_ip = bound.ip();
        let advertised_ips: Vec<_> = (!bound_ip.is_unspecified()).then_some(bound_ip).into_iter().collect();
        let service = ServiceInfo::new(
            MDNS_SERVICE_TYPE, &instance_name, &host_name, advertised_ips.as_slice(), bound.port(), props,
        ).map_err(|e| NetworkError::Mdns(e.to_string()))?;
        let service = if bound_ip.is_unspecified() { service.enable_addr_auto() } else { service };

        let fullname = service.get_fullname().to_string();
        daemon
            .register(service)
            .map_err(|e| NetworkError::Mdns(e.to_string()))?;

        let receiver = daemon
            .browse(MDNS_SERVICE_TYPE)
            .map_err(|e| NetworkError::Mdns(e.to_string()))?;

        let (tx, rx) = mpsc::channel(64);
        let own_id = device_id;
        let peer_fullnames = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let peer_fullnames_bg = peer_fullnames.clone();

        std::thread::spawn(move || {
            let mut instances = MdnsInstanceIndex::default();
            while let Ok(event) = receiver.recv() {
                if let ServiceEvent::ServiceRemoved(_, ref name) = event {
                    if let Some(id) = instances.remove(name) {
                        peer_fullnames_bg
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id);
                        if tx.blocking_send(DiscoveryUpdate::Removed(id)).is_err() { break; }
                    }
                }
                if let ServiceEvent::ServiceResolved(info) = event {
                    let props = info.get_properties();
                    let Some(id_str) = props.get_property_val_str("id") else {
                        continue;
                    };
                    let Ok(peer_id) = DeviceId::from_hex(id_str) else {
                        continue;
                    };
                    if peer_id == own_id {
                        continue;
                    }
                    let version: u32 = props
                        .get_property_val_str("v")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    let name = props
                        .get_property_val_str("name")
                        .unwrap_or("UniSync Peer")
                        .to_string();
                    let platform = match props
                        .get_property_val_str("os")
                        .and_then(|s| s.parse::<u8>().ok())
                    {
                        Some(0) => PlatformKind::MacOs,
                        Some(1) => PlatformKind::Windows,
                        Some(2) => PlatformKind::Linux,
                        Some(3) => PlatformKind::Android,
                        Some(4) => PlatformKind::Ios,
                        Some(5) => PlatformKind::Browser,
                        _ => PlatformKind::Headless,
                    };
                    let iroh_node_id = props
                        .get_property_val_str("iroh")
                        .map(|s| s.to_string());
                    instances.record(info.get_fullname(), peer_id);
                    peer_fullnames_bg
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(peer_id, info.get_fullname().to_owned());
                    let now = now_unix_ms();
                    let mut endpoints: Vec<EndpointAddr> = info
                        .get_addresses()
                        .iter()
                        .filter_map(|ip| {
                            let std_ip = ip.to_ip_addr();
                            let tier = match std_ip {
                                IpAddr::V4(v4) => {
                                    if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()
                                    {
                                        return None;
                                    }
                                    classify_ipv4(v4, false)
                                }
                                IpAddr::V6(v6) => {
                                    if v6.is_loopback()
                                        || v6.is_unspecified()
                                        || is_ipv6_link_local(v6)
                                    {
                                        return None;
                                    }
                                    classify_ipv6(v6, false)
                                }
                            };
                            Some(EndpointAddr {
                                ip: std_ip.to_string(),
                                port: info.get_port(),
                                // DNS-SD does not carry a remote interface prefix.
                                prefix_len: 0,
                                tier,
                                interface_name: None,
                                last_seen_ms: now,
                            })
                        })
                        .collect();
                    // Prefer IPv4 LAN first, then MeshVpn IPv4, then routable IPv6
                    endpoints.sort_by(|a, b| {
                        a.tier
                            .cmp(&b.tier)
                            .then_with(|| a.ip.contains(':').cmp(&b.ip.contains(':')))
                            .then_with(|| a.ip.cmp(&b.ip))
                    });
                    endpoints.dedup_by(|a, b| a.ip == b.ip && a.port == b.port);

                    if tx.blocking_send(DiscoveryUpdate::Resolved(DiscoveredPeer {
                        device_id: peer_id,
                        device_name: name,
                        platform,
                        iroh_node_id,
                        endpoints,
                        protocol_version: version,
                        supports_nearby_pairing: props.get_property_val_str("nearby-pair") == Some("1"),
                    })).is_err() { break; }
                }
            }
        });

        Ok((
            Self {
                daemon,
                fullname,
                peer_fullnames,
            },
            rx,
        ))
    }

    /// Proactively confirms whether a discovered peer is still alive on the LAN (RFC 6762 §10.4).
    /// If the peer does not respond within `timeout`, `mdns-sd` flushes its stale cache records
    /// and emits `ServiceRemoved`, evicting the ghost entry without waiting for the 120s TTL.
    pub fn verify_peer(&self, peer_id: DeviceId, timeout: std::time::Duration) {
        let fullname = self
            .peer_fullnames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&peer_id)
            .cloned()
            .unwrap_or_else(|| {
                format!("unisync-{}.{MDNS_SERVICE_TYPE}", &peer_id.to_hex()[..12])
            });
        let _ = self.daemon.verify(fullname, timeout);
    }

    pub fn shutdown(self) {
        let grace = std::time::Duration::from_millis(250);
        // Wait briefly for the mDNS daemon thread to flush its TTL=0 goodbye packet and exit
        // before process teardown or an immediate restart registers the same instance name.
        if let Ok(rx) = self.daemon.unregister(&self.fullname) {
            let _ = rx.recv_timeout(grace);
        }
        if let Ok(rx) = self.daemon.shutdown() {
            let _ = rx.recv_timeout(grace);
        }
    }
}

#[test]
fn reconnect_matches_ip_family_and_preserves_interface_scope() {
    let address = |value: &str| value.parse::<SocketAddr>().unwrap();
    let dual = address("[::]:9310");
    let v4 = address("127.0.0.1:9100");
    let v6 = address("[::1]:9100");
    let scoped = address("[fe80::1%3]:9310");
    assert_eq!(fresh_client_bind(dual, v4), address("0.0.0.0:0"));
    assert_eq!(fresh_client_bind(dual, v6), address("[::]:0"));
    assert_eq!(fresh_client_bind(v4, v4), address("127.0.0.1:0"));
    assert_eq!(fresh_client_bind(scoped, v6), address("[fe80::1%3]:0"));
}

#[cfg(test)]
mod mdns_tests {
    use super::*;

    #[test]
    fn instance_index_matches_case_insensitively_and_preserves_renamed_live_instance() {
        let mut idx = MdnsInstanceIndex::default();
        let peer_a = DeviceId::from_ed25519_pub(&[0x11; 32]);
        let peer_b = DeviceId::from_ed25519_pub(&[0x22; 32]);

        idx.record("UniSync-1111._unisync._tcp.local.", peer_a);
        idx.record("unisync-2222._unisync._tcp.local.", peer_b);

        // DNS names are case-insensitive: lowercase ServiceRemoved evicts mixed-case record.
        assert_eq!(idx.remove("unisync-1111._unisync._tcp.local."), Some(peer_a));
        assert_eq!(idx.remove("unisync-1111._unisync._tcp.local."), None);

        // Conflict rename: removing old instance must not evict peer_b while new instance is live.
        idx.record("unisync-2222-2._unisync._tcp.local.", peer_b);
        assert_eq!(idx.remove("unisync-2222._unisync._tcp.local."), None);
        assert_eq!(
            idx.latest_fullname.get(&peer_b).map(String::as_str),
            Some("unisync-2222-2._unisync._tcp.local.")
        );
        assert_eq!(
            idx.remove("UNISYNC-2222-2._UNISYNC._TCP.LOCAL."),
            Some(peer_b)
        );
        assert!(idx.latest_fullname.is_empty());
    }
}
