//! Room on the drive that holds the music. The database usually shares it, so downloads stop well
//! before it is full.

use std::{ffi::CString, os::unix::ffi::OsStrExt, path::Path};

/// Kept free on the drive; a tenth of a small one.
const RESERVE: u64 = 5 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub free: u64,
    pub total: u64,
}

impl Space {
    pub fn reserve(self) -> u64 {
        RESERVE.min(self.total / 10)
    }
    /// Nothing more is downloaded until there is room again.
    pub fn full(self) -> bool {
        self.free < self.reserve()
    }
    /// Close enough to [`Space::full`] to tell the administrator.
    pub fn low(self) -> bool {
        self.free < self.reserve().saturating_mul(3)
    }
}

/// `None` when the drive can't be asked; nothing is held back then. Runs off the async threads
/// because a network drive that went away blocks.
pub async fn space(path: &Path) -> Option<Space> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    tokio::task::spawn_blocking(move || {
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let asked = unsafe { libc::statvfs(path.as_ptr(), &mut stat) } == 0;
        (asked && stat.f_blocks > 0).then(|| Space {
            free: stat.f_bavail as u64 * stat.f_frsize as u64,
            total: stat.f_blocks as u64 * stat.f_frsize as u64,
        })
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_stop_before_the_drive_is_full() {
        let gb: u64 = 1 << 30;
        let at = |free, total| Space { free: free * gb, total: total * gb };
        assert!(!at(16, 500).low() && at(14, 500).low() && !at(5, 500).full() && at(4, 500).full());
        // A small drive keeps a tenth rather than most of itself.
        assert!(!at(7, 20).low() && at(5, 20).low() && !at(2, 20).full() && at(1, 20).full());
    }

    #[tokio::test]
    async fn a_missing_drive_holds_nothing_back() {
        assert!(space(Path::new("/")).await.is_some_and(|space| space.free <= space.total));
        assert!(space(Path::new("/no/such/drive")).await.is_none());
    }
}
