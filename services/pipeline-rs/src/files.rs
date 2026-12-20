use crate::{model::validate_id, proto::LibraryEntry};
use anyhow::{bail, Context, Result};
use std::{
    ffi::CString,
    fs::File,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};

pub struct Root(OwnedFd);
fn open_at(fd: i32, name: &str, directory: bool) -> Result<OwnedFd> {
    let name = CString::new(name)?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let result = unsafe { libc::openat(fd, name.as_ptr(), flags) };
    if result < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(result) })
}
impl Root {
    pub fn new(path: &Path) -> Result<Self> {
        let canonical =
            std::fs::canonicalize(path).context("Cannot access existing music mount")?;
        let name = CString::new(canonical.as_os_str().as_bytes())?;
        let fd = unsafe {
            libc::open(
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            bail!("Cannot open existing music mount");
        }
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
    pub fn validate(&self, entry: &LibraryEntry) -> Result<()> {
        validate_id(&entry.id)?;
        let parts: Vec<_> = entry.id.split('/').collect();
        let mut dir = open_at(self.0.as_raw_fd(), ".", true)?;
        for part in &parts[..parts.len() - 1] {
            dir = open_at(dir.as_raw_fd(), part, true)
                .context("Cannot access worker-mounted library directory without symlinks")?;
        }
        let file = File::from(
            open_at(dir.as_raw_fd(), parts[parts.len() - 1], false)
                .context("Cannot access worker-mounted library file without symlinks")?,
        );
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() != entry.size_bytes {
            bail!("Worker-mounted library file does not match media scan");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::symlink,
        time::{SystemTime, UNIX_EPOCH},
    };
    #[test]
    fn forbids_symlinks_and_checks_size() {
        let dir = std::env::current_dir().unwrap().join(format!(
            ".file-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("root")).unwrap();
        fs::write(dir.join("root/song.mp3"), b"abcd").unwrap();
        fs::write(dir.join("outside.mp3"), b"abcd").unwrap();
        symlink("../outside.mp3", dir.join("root/link.mp3")).unwrap();
        symlink("..", dir.join("root/dir")).unwrap();
        let root = Root::new(&dir.join("root")).unwrap();
        let mut e = LibraryEntry {
            id: "song.mp3".into(),
            is_directory: false,
            size_bytes: 4,
            metadata: None,
            duration_ms: None,
            codec: None,
        };
        assert!(root.validate(&e).is_ok());
        e.size_bytes = 3;
        assert!(root.validate(&e).is_err());
        e.size_bytes = 4;
        for id in ["link.mp3", "dir/outside.mp3", "../outside.mp3"] {
            e.id = id.into();
            assert!(root.validate(&e).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
