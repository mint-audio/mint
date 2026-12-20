//! What differs between Linux, macOS and Windows when plugins and Mint write files.

use std::{fs::File, io, path::Path};

#[cfg(unix)]
pub(crate) use std::os::unix::fs::FileExt;

#[cfg(windows)]
pub(crate) trait FileExt {
    fn write_all_at(&self, data: &[u8], at: u64) -> io::Result<()>;
    fn read_exact_at(&self, data: &mut [u8], at: u64) -> io::Result<()>;
}

#[cfg(windows)]
impl FileExt for File {
    fn write_all_at(&self, mut data: &[u8], mut at: u64) -> io::Result<()> {
        while !data.is_empty() {
            let written = std::os::windows::fs::FileExt::seek_write(self, data, at)?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[written..];
            at += written as u64;
        }
        Ok(())
    }

    fn read_exact_at(&self, mut data: &mut [u8], mut at: u64) -> io::Result<()> {
        while !data.is_empty() {
            let read = std::os::windows::fs::FileExt::seek_read(self, data, at)?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            data = &mut data[read..];
            at += read as u64;
        }
        Ok(())
    }
}

/// Private to this process and gone with it, whatever ends it.
#[cfg(target_os = "linux")]
pub(crate) fn unnamed_file(directory: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE | libc::O_EXCL)
        .open(directory)
}

/// The same for systems without nameless files: it has a name for a moment, and on Windows until it is
/// closed, which happens with the process.
#[cfg(not(target_os = "linux"))]
pub(crate) fn unnamed_file(directory: &Path) -> io::Result<File> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut options = File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0400_0000); // FILE_FLAG_DELETE_ON_CLOSE
    loop {
        let path = directory.join(format!(".mint-{}-{}.part", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match options.open(&path) {
            Ok(file) => {
                #[cfg(unix)]
                std::fs::remove_file(path)?;
                return Ok(file);
            }
            // From an earlier process with the same number.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}
