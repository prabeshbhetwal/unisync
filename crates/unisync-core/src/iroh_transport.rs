//! Tier 3 Internet P2P QUIC transport powered by `iroh 1.6`.
//!
//! Uses the device's exact `Ed25519` secret key as the `iroh` identity (`EndpointId`),
//! providing mandatory TLS 1.3 mutual authentication, UDP hole-punching across NATs/5G,
//! and automatic encrypted public relay fallback at $0 hosting cost.

#[cfg(feature = "iroh-transport")]
use crate::crypto::DeviceIdentity;
#[cfg(feature = "iroh-transport")]
use crate::network::{NetworkError, UNISYNC_PAIR_ALPN};
#[cfg(feature = "iroh-transport")]
use iroh::endpoint::presets;
#[cfg(feature = "iroh-transport")]
use iroh::{Endpoint, EndpointId, SecretKey};
#[cfg(feature = "iroh-transport")]
use std::str::FromStr;
#[cfg(feature = "iroh-transport")]
use unisync_protocol::{decode_payload, encode_frame, WireMessage, MAX_FRAME_SIZE, UNISYNC_ALPN};

#[cfg(feature = "iroh-transport")]
pub struct IrohTransport {
    endpoint: Endpoint,
}

#[cfg(feature = "iroh-transport")]
impl IrohTransport {
    /// Binds an `iroh` P2P QUIC endpoint using the device's Ed25519 secret key.
    pub async fn bind(identity: &DeviceIdentity) -> Result<Self, NetworkError> {
        let secret = SecretKey::from_bytes(&identity.ed25519_secret_bytes());
        #[cfg(test)]
        let endpoint = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            Endpoint::builder(presets::Minimal)
                .secret_key(secret)
                .alpns(vec![UNISYNC_ALPN.to_vec(), UNISYNC_PAIR_ALPN.to_vec()])
                .bind(),
        )
        .await
        .map_err(|_| NetworkError::Quic("iroh endpoint bind timed out".into()))?
        .map_err(|e| NetworkError::Quic(e.to_string()))?;
        #[cfg(not(test))]
        let endpoint = {
            let ep = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                Endpoint::builder(presets::N0)
                    .secret_key(secret)
                    .alpns(vec![UNISYNC_ALPN.to_vec(), UNISYNC_PAIR_ALPN.to_vec()])
                    .bind(),
            )
            .await
            .map_err(|_| NetworkError::Quic("iroh endpoint bind timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
            // Wait briefly for relay registration / address discovery so peers can dial immediately.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(4), ep.online()).await;
            ep
        };
        Ok(Self { endpoint })
    }

    /// Cancellable variant of [`Self::bind`] that closes any newly bound endpoint cleanly if
    /// shutdown fires while waiting for `endpoint.online()`.
    pub(crate) async fn bind_cancellable(
        identity: &DeviceIdentity,
        stop: &mut tokio::sync::broadcast::Receiver<()>,
    ) -> Result<Option<Self>, NetworkError> {
        let secret = SecretKey::from_bytes(&identity.ed25519_secret_bytes());
        #[cfg(test)]
        let bind_fut = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            Endpoint::builder(presets::Minimal)
                .secret_key(secret)
                .alpns(vec![UNISYNC_ALPN.to_vec(), UNISYNC_PAIR_ALPN.to_vec()])
                .bind(),
        );
        #[cfg(not(test))]
        let bind_fut = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            Endpoint::builder(presets::N0)
                .secret_key(secret)
                .alpns(vec![UNISYNC_ALPN.to_vec(), UNISYNC_PAIR_ALPN.to_vec()])
                .bind(),
        );
        let endpoint = tokio::select! {
            _ = stop.recv() => return Ok(None),
            res = bind_fut => res
                .map_err(|_| NetworkError::Quic("iroh endpoint bind timed out".into()))?
                .map_err(|e| NetworkError::Quic(e.to_string()))?,
        };
        #[cfg(not(test))]
        let cancelled = tokio::select! {
            _ = stop.recv() => true,
            _ = tokio::time::timeout(std::time::Duration::from_secs(4), endpoint.online()) => false,
        };
        #[cfg(test)]
        let cancelled = stop.try_recv().is_ok();
        if cancelled {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(1500), endpoint.close())
                .await;
            return Ok(None);
        }
        Ok(Some(Self { endpoint }))
    }

    /// Returns the string-encoded `EndpointId` advertised in QR codes, mDNS TXT, and Circle profiles.
    pub fn node_id_string(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Dials a trusted peer over `iroh` P2P QUIC using its `EndpointId` string.
    /// `iroh` verifies TLS 1.3 possession of the exact Ed25519 key matching `node_id_str`.
    pub async fn connect_trusted_peer(
        &self,
        node_id_str: &str,
    ) -> Result<iroh::endpoint::Connection, NetworkError> {
        let endpoint_id = EndpointId::from_str(node_id_str)
            .map_err(|e| NetworkError::Quic(format!("invalid iroh node id: {e}")))?;
        self.endpoint
            .connect(endpoint_id, UNISYNC_ALPN)
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))
    }

    pub(crate) async fn connect_trusted_with_hint(
        &self, node_id: &str, hint: Option<&str>,
    ) -> Result<iroh::endpoint::Connection, NetworkError> {
        let id = EndpointId::from_str(node_id).map_err(|e| NetworkError::Quic(e.to_string()))?;
        let addr = hint.and_then(|value| serde_json::from_str::<iroh::EndpointAddr>(value).ok())
            .filter(|addr| addr.id == id).unwrap_or_else(|| id.into());
        self.endpoint.connect(addr, UNISYNC_ALPN).await.map_err(|e| NetworkError::Quic(e.to_string()))
    }

    /// Dials a peer over `iroh` specifically for SPAKE2 pairing (`/unisync/pair/1`).
    pub async fn connect_for_pairing(
        &self,
        node_id_str: &str,
    ) -> Result<iroh::endpoint::Connection, NetworkError> {
        let endpoint_id = EndpointId::from_str(node_id_str)
            .map_err(|e| NetworkError::Quic(format!("invalid iroh node id: {e}")))?;
        self.endpoint
            .connect(endpoint_id, UNISYNC_PAIR_ALPN)
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))
    }

    pub async fn close(self) {
        self.endpoint.close().await;
    }
}

#[cfg(feature = "iroh-transport")]
pub async fn write_iroh_message(
    send: &mut iroh::endpoint::SendStream,
    msg: &WireMessage,
) -> Result<(), NetworkError> {
    let framed = if crate::network::is_heavy_wire_message(msg) {
        let owned = msg.clone();
        tokio::task::spawn_blocking(move || encode_frame(&owned))
            .await
            .map_err(|e| NetworkError::Quic(format!("iroh wire encode worker failed: {e}")))??
    } else {
        encode_frame(msg)?
    };
    send.write_all(&framed)
        .await
        .map_err(|e| NetworkError::Quic(e.to_string()))?;
    Ok(())
}

#[cfg(feature = "iroh-transport")]
pub async fn read_iroh_message(
    recv: &mut iroh::endpoint::RecvStream,
) -> Result<Option<WireMessage>, NetworkError> {
    read_iroh_message_within(recv, MAX_FRAME_SIZE).await
}

/// [`read_iroh_message`] with a lower limit, for peers that are not trusted yet.
#[cfg(feature = "iroh-transport")]
pub(crate) async fn read_iroh_message_within(
    recv: &mut iroh::endpoint::RecvStream,
    max: usize,
) -> Result<Option<WireMessage>, NetworkError> {
    let mut len_buf = [0u8; 4];
    match recv.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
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
    let decoded = if payload.len() >= crate::network::CBOR_BLOCKING_OFFLOAD_BYTES {
        tokio::task::spawn_blocking(move || decode_payload(&payload))
            .await
            .map_err(|e| NetworkError::Quic(format!("iroh wire decode worker failed: {e}")))??
    } else {
        decode_payload(&payload)?
    };
    Ok(Some(decoded))
}
