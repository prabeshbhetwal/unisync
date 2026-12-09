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
    pub fn for_platform(platform: PlatformKind) -> Self {
        let limit_mib = match platform {
            PlatformKind::Android => 10,
            PlatformKind::Ios => 5,
            PlatformKind::MacOs => 50,
            PlatformKind::Windows => 100,
            PlatformKind::Linux => 25,
            PlatformKind::Browser | PlatformKind::Headless => 0,
        };
        Self {
            mode: if limit_mib == 0 {
                ClipboardDownloadMode::TextOnly
            } else {
                ClipboardDownloadMode::SizeLimit
            },
            limit_bytes: limit_mib * 1024 * 1024,
        }
    }

    pub fn is_valid(self) -> bool {
        match self.mode {
            ClipboardDownloadMode::SizeLimit => (1..=i64::MAX as u64).contains(&self.limit_bytes),
            _ => self.limit_bytes == 0,
        }
    }

    pub fn allows_text(self) -> bool {
        self.mode != ClipboardDownloadMode::Off
    }

    pub fn allows_attachment(self, size_bytes: u64) -> bool {
        self.mode == ClipboardDownloadMode::SizeLimit && size_bytes <= self.limit_bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedClipboardDownloadPolicy {
    pub revision: HlcTimestamp,
    pub policy: ClipboardDownloadPolicy,
    pub signature: Vec<u8>,
}
