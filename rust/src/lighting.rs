//! The lighting flag was removed in 18w06a and returned under a new name
//! in 19w02a. A stale tag in a converted world does not change its format.
#[derive(Clone, Copy)]
pub(crate) enum LightFlag {
    Populated,
    Absent,
    On,
}

impl LightFlag {
    pub fn for_version(version: i64) -> Self {
        match version {
            ..=1465 => Self::Populated,
            1466..=1920 => Self::Absent,
            _ => Self::On,
        }
    }

    pub fn name(self) -> Option<&'static str> {
        match self {
            Self::Populated => Some("LightPopulated"),
            Self::Absent => None,
            Self::On => Some("isLightOn"),
        }
    }
}
