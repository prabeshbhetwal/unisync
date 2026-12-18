use crate::{HlcTimestamp, PlatformKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardDownloadMode {
    Off,
    TextOnly,
    SizeLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardDownloadPolicy {
    pub mode: ClipboardDownloadMode,
    pub limit_bytes: u64,
}

impl ClipboardDownloadPolicy {
    /// Keep the v1 signed shape and a positive size_limit. Older peers apply this as
    /// an 8 PiB minus one byte cap. This is the largest exact integer shared by JS,
    /// JNI, Swift and SQLite. Zero remains invalid, never an opt-in to unlimited.
    pub const UNLIMITED: Self = Self {
        mode: ClipboardDownloadMode::SizeLimit,
        limit_bytes: (1 << 53) - 1,
    };

    pub fn for_platform(platform: PlatformKind) -> Self {
        match platform {
            PlatformKind::Browser | PlatformKind::Headless => Self {
                mode: ClipboardDownloadMode::TextOnly,
                limit_bytes: 0,
            },
            _ => Self {
                mode: ClipboardDownloadMode::SizeLimit,
                limit_bytes: 100 * 1024 * 1024,
            },
        }
    }

    pub fn is_valid(self) -> bool {
        match self.mode {
            ClipboardDownloadMode::SizeLimit => {
                (1..=Self::UNLIMITED.limit_bytes).contains(&self.limit_bytes)
            }
            _ => self.limit_bytes == 0,
        }
    }

    pub fn allows_text(self) -> bool {
        self.is_valid() && self.mode != ClipboardDownloadMode::Off
    }

    pub fn allows_attachment(self, size_bytes: u64) -> bool {
        self.is_valid()
            && self.mode == ClipboardDownloadMode::SizeLimit
            && size_bytes <= i64::MAX as u64 // storage and native bridges use signed byte counts
            && (self == Self::UNLIMITED || size_bytes <= self.limit_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedClipboardDownloadPolicy {
    pub revision: HlcTimestamp,
    pub policy: ClipboardDownloadPolicy,
    pub signature: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_unlimited_and_privacy_modes_are_distinct() {
        let mib = 1024 * 1024;
        let mut policy = ClipboardDownloadPolicy::for_platform(PlatformKind::Android);
        assert_eq!(policy.limit_bytes, 100 * mib);
        for bytes in [1, 100 * mib, 251 * mib, 4096 * mib + 13] {
            policy.limit_bytes = bytes;
            assert!(policy.allows_attachment(bytes));
            assert!(!policy.allows_attachment(bytes + 1));
        }
        for bytes in [0, 1 << 53, i64::MAX as u64, u64::MAX] {
            policy.limit_bytes = bytes;
            assert!(!policy.allows_attachment(0));
            assert!(!policy.allows_text());
        }
        for mode in [ClipboardDownloadMode::TextOnly, ClipboardDownloadMode::Off] {
            let policy = ClipboardDownloadPolicy {
                mode,
                limit_bytes: 0,
            };
            assert!(!policy.allows_attachment(0));
            assert_eq!(
                policy.allows_text(),
                mode == ClipboardDownloadMode::TextOnly
            );
        }
        let unlimited = ClipboardDownloadPolicy::UNLIMITED;
        assert!(unlimited.is_valid());
        assert!(unlimited.allows_attachment(unlimited.limit_bytes + 1));
        assert!(!unlimited.allows_attachment(u64::MAX));
        assert!(unlimited.allows_text());
    }

    #[test]
    fn unlimited_is_a_v1_positive_cap_with_unchanged_signing_bytes() {
        #[derive(Serialize, Deserialize)]
        struct LegacyPolicy {
            mode: String,
            limit_bytes: u64,
        }
        let mut encoded = Vec::new();
        ciborium::into_writer(&ClipboardDownloadPolicy::UNLIMITED, &mut encoded).unwrap();
        let legacy: LegacyPolicy = ciborium::from_reader(encoded.as_slice()).unwrap();
        assert_eq!(legacy.mode, "size_limit");
        assert_eq!(legacy.limit_bytes, 9_007_199_254_740_991);
        let mut reencoded = Vec::new();
        ciborium::into_writer(&legacy, &mut reencoded).unwrap();
        assert_eq!(reencoded, encoded);
        assert!(serde_json::from_str::<ClipboardDownloadPolicy>(
            r#"{"mode":"unknown","limit_bytes":0}"#
        )
        .is_err());
    }
}
