//! Self-contained SQLCipher 4 + SQLite 3.54 + libtomcrypt static library crate.
//!
//! Linked alongside `rusqlite` (`in_gecko` bindings-only mode) so every UniSync target
//! (Windows, macOS, Linux, Android NDK, iOS) gets full page-level SQLCipher 4 encryption
//! with zero OpenSSL or Perl build dependencies.

/// Marker symbol to ensure linkers retain the static `unisync_sqlcipher` archive.
pub fn init() {}
