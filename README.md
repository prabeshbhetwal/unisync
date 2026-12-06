<img src="assets/icon.svg" width="64" height="64" alt="UniSync">

# UniSync

**Free, open-source, end-to-end encrypted universal clipboard & instant file sync across macOS, Windows, Android, Linux, and iOS.**

- **100% Free & Open Source (`GPL-3.0-or-later`)** — Zero paywalls, zero subscriptions, zero ads, zero telemetry.
- **Always-On E2EE & Encrypted Local Storage** — RFC 9382 SPAKE2 pairing (6-digit PIN / QR) into a Signed Device Circle, mandatory QUIC TLS 1.3 mTLS transport, and SQLCipher-encrypted local history protected by OS Keychain / DPAPI / Android Keystore / `libsecret`.
- **4-Tier $0 Connectivity** — Instant mDNS LAN P2P → Tailscale / WireGuard / ZeroTier mesh NICs → built-in `iroh` QUIC NAT traversal → optional self-hosted zero-knowledge offline relay.
- **Native OS Fidelity** — 7 multi-representation clipboard types (Text, URL, HTML, RTF, Image, File/Folder, Color), lazy on-demand large-file streaming, non-activating quick-picker (compact vertical popover default + optional horizontal bottom strip), direct auto-paste, and synced deletes/pins/tags.

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) — Complete system design, security & protocol specification, and phased roadmap.
- [research/INDEX.md](research/INDEX.md) — Clean-room reverse-engineering research dossier that informed UniSync's design.
- [LICENSE](LICENSE) — GNU General Public License v3.0 or later.
