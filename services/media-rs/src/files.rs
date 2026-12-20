use std::{
    ffi::{CStr, CString},
    fs::File,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
};

use crate::{metadata, proto::LibraryEntry};

const MAX_ID: usize = 4096;

pub struct ScanPage {
    pub entries: Vec<LibraryEntry>,
    pub next_cursor: u64,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid relative media identifier",
    )
}

fn components(id: &str, root_ok: bool) -> io::Result<Vec<&str>> {
    if id.is_empty() && root_ok {
        return Ok(Vec::new());
    }
    if id.is_empty()
        || id.len() > MAX_ID
        || id.starts_with('/')
        || id.contains('\\')
        || id.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    let parts: Vec<_> = id.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.len() > 255)
    {
        return Err(invalid());
    }
    Ok(parts)
}

fn open_at(dir: &impl AsRawFd, name: &str, directory: bool) -> io::Result<OwnedFd> {
    let name = CString::new(name).map_err(|_| invalid())?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

#[derive(Clone)]
pub struct Root {
    directory: std::sync::Arc<OwnedFd>,
}

impl Root {
    pub fn new(path: &Path) -> io::Result<Self> {
        use std::os::unix::ffi::OsStrExt;
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| invalid())?;
        let fd = unsafe {
            libc::open(
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            directory: std::sync::Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }),
        })
    }

    fn directory(&self, id: &str) -> io::Result<OwnedFd> {
        let parts = components(id, true)?;
        let mut current = open_at(&*self.directory, ".", true)?;
        for part in parts {
            current = open_at(&current, part, true)?;
        }
        Ok(current)
    }

    pub fn file(&self, id: &str) -> io::Result<(File, &'static str)> {
        let parts = components(id, false)?;
        let name = parts.last().ok_or_else(invalid)?;
        let content_type = content_type(name).ok_or_else(invalid)?;
        let mut dir = open_at(&*self.directory, ".", true)?;
        for part in &parts[..parts.len() - 1] {
            dir = open_at(&dir, part, true)?;
        }
        let file = File::from(open_at(&dir, name, false)?);
        if !file.metadata()?.is_file() {
            return Err(invalid());
        }
        Ok((file, content_type))
    }

    pub fn scan(&self, id: &str, cursor: u64, limit: u32) -> io::Result<ScanPage> {
        if cursor > libc::c_long::MAX as u64 {
            return Err(invalid());
        }
        let dir = self.directory(id)?;
        let fd = std::os::fd::IntoRawFd::into_raw_fd(dir);
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            unsafe {
                libc::close(fd);
            }
            return Err(io::Error::last_os_error());
        }
        struct Dir(*mut libc::DIR);
        impl Drop for Dir {
            fn drop(&mut self) {
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }
        let stream = Dir(stream);
        if cursor != 0 {
            unsafe {
                libc::seekdir(stream.0, cursor as libc::c_long);
            }
        }
        let mut entries = Vec::new();
        for _ in 0..limit {
            unsafe {
                *libc::__errno_location() = 0;
            }
            let entry = unsafe { libc::readdir(stream.0) };
            if entry.is_null() {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(0) {
                    return Err(error);
                }
                return Ok(ScanPage {
                    entries,
                    next_cursor: 0,
                });
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let Ok(name) = name.to_str() else { continue };
            if name == "." || name == ".." {
                continue;
            }
            let child = if id.is_empty() {
                name.to_owned()
            } else {
                format!("{id}/{name}")
            };
            if components(&child, false).is_err() {
                continue;
            }
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::fstatat(
                    libc::dirfd(stream.0),
                    (*entry).d_name.as_ptr(),
                    &mut stat,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
            match stat.st_mode & libc::S_IFMT {
                libc::S_IFDIR => entries.push(LibraryEntry {
                    id: child,
                    is_directory: true,
                    size_bytes: 0,
                    metadata: None,
                    duration_ms: None,
                    codec: None,
                }),
                libc::S_IFREG if content_type(name).is_some() => {
                    let (mut file, _) = self.file(&child)?;
                    let size_bytes = file.metadata()?.len();
                    let fallback = Path::new(name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(name);
                    let parsed = metadata::parse(&mut file, fallback)?;
                    entries.push(LibraryEntry {
                        id: child,
                        is_directory: false,
                        size_bytes,
                        metadata: Some(parsed.metadata),
                        duration_ms: parsed.duration_ms,
                        codec: parsed.codec,
                    });
                }
                _ => {}
            }
        }
        let next = unsafe { libc::telldir(stream.0) };
        if next <= 0 {
            return Err(io::Error::other("directory cursor unavailable"));
        }
        Ok(ScanPage {
            entries,
            next_cursor: next as u64,
        })
    }
}

fn content_type(name: &str) -> Option<&'static str> {
    match Path::new(name)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "mp3" => Some("audio/mpeg"),
        "flac" => Some("audio/flac"),
        "ogg" | "oga" => Some("audio/ogg"),
        "opus" => Some("audio/ogg"),
        "m4a" | "mp4" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "wav" | "wave" => Some("audio/wav"),
        "aiff" | "aif" => Some("audio/aiff"),
        _ => None,
    }
}

pub fn range(size: u64, offset: u64, length: Option<u64>) -> io::Result<u64> {
    if offset > size {
        return Err(invalid());
    }
    let remaining = size - offset;
    let length = length.unwrap_or(remaining);
    if length > remaining {
        return Err(invalid());
    }
    Ok(length)
}

pub fn http_range(size: u64, header: Option<&str>) -> (u32, u64, u64) {
    let Some(header) = header.filter(|value| !value.is_empty()) else {
        return (200, 0, size);
    };
    let invalid = (416, 0, 0);
    let Some(value) = header.strip_prefix("bytes=") else {
        return invalid;
    };
    let Some((start, end)) = value.split_once('-') else {
        return invalid;
    };
    if (start.is_empty() && end.is_empty())
        || !start.bytes().all(|byte| byte.is_ascii_digit())
        || !end.bytes().all(|byte| byte.is_ascii_digit())
        || size == 0
    {
        return invalid;
    }
    let number = |value: &str| {
        value.bytes().fold(0u64, |number, digit| {
            number
                .saturating_mul(10)
                .saturating_add(u64::from(digit - b'0'))
        })
    };
    let (start, end) = if start.is_empty() {
        let suffix = number(end);
        if suffix == 0 {
            return invalid;
        }
        (size.saturating_sub(suffix), size - 1)
    } else {
        let start = number(start);
        let end = if end.is_empty() {
            size - 1
        } else {
            number(end).min(size - 1)
        };
        (start, end)
    };
    if start >= size || end < start {
        return invalid;
    }
    (206, start, end - start + 1)
}

// Do not retain an arbitrarily long gRPC range string while conversion waits.
pub fn compact_http_range(header: Option<String>) -> Option<String> {
    let value = header?;
    if value.len() <= 64 {
        return Some(value);
    }
    let invalid = || Some("invalid".to_owned());
    let Some(value) = value.strip_prefix("bytes=") else {
        return invalid();
    };
    let Some((start, end)) = value.split_once('-') else {
        return invalid();
    };
    if (start.is_empty() && end.is_empty())
        || !start.bytes().all(|byte| byte.is_ascii_digit())
        || !end.bytes().all(|byte| byte.is_ascii_digit())
    {
        return invalid();
    }
    let number = |value: &str| {
        if value.is_empty() {
            String::new()
        } else {
            value
                .bytes()
                .fold(0u64, |number, digit| {
                    number
                        .saturating_mul(10)
                        .saturating_add(u64::from(digit - b'0'))
                })
                .to_string()
        }
    };
    Some(format!("bytes={}-{}", number(start), number(end)))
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
    fn range_edges() {
        assert_eq!(range(10, 4, None).unwrap(), 6);
        assert_eq!(range(10, 10, Some(0)).unwrap(), 0);
        assert!(range(10, 11, None).is_err());
        assert!(range(10, 9, Some(2)).is_err());
        assert!(range(10, 1, Some(u64::MAX)).is_err());
    }

    #[test]
    fn http_range_edges() {
        assert_eq!(http_range(10, None), (200, 0, 10));
        assert_eq!(http_range(10, Some("")), (200, 0, 10));
        assert_eq!(http_range(10, Some("bytes=2-5")), (206, 2, 4));
        assert_eq!(http_range(10, Some("bytes=7-")), (206, 7, 3));
        assert_eq!(http_range(10, Some("bytes=-3")), (206, 7, 3));
        assert_eq!(
            http_range(10, Some("bytes=0-999999999999999999999999")),
            (206, 0, 10)
        );
        assert_eq!(
            http_range(10, Some("bytes=-999999999999999999999999")),
            (206, 0, 10)
        );
        for header in [
            "bytes=10-",
            "bytes=-0",
            "bytes=-",
            "bytes=4-1",
            "bytes=0-1,4-5",
            "bytes=1e2-",
            "bytes=999999999999999999999999-",
            "items=0-1",
        ] {
            assert_eq!(http_range(10, Some(header)), (416, 0, 0), "{header}");
        }
        assert_eq!(http_range(0, Some("bytes=0-")), (416, 0, 0));
        for header in [
            format!("bytes=0-{}", "9".repeat(200)),
            format!("bytes=-{}", "0".repeat(200)),
            format!("bytes={}1-2", "0".repeat(200)),
            format!("bytes=0-{},1-2", "9".repeat(200)),
        ] {
            let compact = compact_http_range(Some(header.clone()));
            for size in [0, 1, 10, u64::MAX] {
                assert_eq!(
                    http_range(size, Some(&header)),
                    http_range(size, compact.as_deref())
                );
            }
        }
    }

    #[test]
    fn path_and_symlink_containment() {
        let dir = std::env::current_dir().unwrap().join(format!(
            "test-media-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("root")).unwrap();
        fs::write(dir.join("outside.mp3"), b"secret").unwrap();
        fs::write(dir.join("root/inside.mp3"), b"audio").unwrap();
        symlink("../outside.mp3", dir.join("root/link.mp3")).unwrap();
        symlink("..", dir.join("root/linkdir")).unwrap();
        let root = Root::new(&dir.join("root")).unwrap();
        for id in [
            "../outside.mp3",
            "/outside.mp3",
            "link.mp3",
            "linkdir/outside.mp3",
            "x/../inside.mp3",
            "x\\inside.mp3",
            "inside.mp3/",
        ] {
            assert!(root.file(id).is_err(), "{id}");
        }
        assert!(root.file("inside.mp3").is_ok());
        let mut cursor = 0;
        let mut ids = Vec::new();
        loop {
            let page = root.scan("", cursor, 2).unwrap();
            ids.extend(page.entries.into_iter().map(|e| e.id));
            cursor = page.next_cursor;
            if cursor == 0 {
                break;
            }
        }
        assert_eq!(ids, vec!["inside.mp3"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scan_exposes_audio_properties() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let root = Root::new(&fixtures).unwrap();
        let page = root.scan("", 0, 256).unwrap();
        let entry = page
            .entries
            .iter()
            .find(|entry| entry.id == "fixture.flac")
            .unwrap();
        assert_eq!(entry.metadata.as_ref().unwrap().title, "Fixture Title");
        assert_eq!(entry.codec.as_deref(), Some("flac"));
        assert_eq!(entry.duration_ms, Some(500));
    }

    #[test]
    fn scan_supports_mp4_and_wave_extensions() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let dir = std::env::current_dir().unwrap().join(format!(
            "test-media-extensions-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        struct TestDir(std::path::PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _dir = TestDir(dir.clone());
        fs::copy(fixtures.join("fixture.m4a"), dir.join("song.MP4")).unwrap();
        fs::copy(fixtures.join("fixture.wav"), dir.join("song.wave")).unwrap();

        let root = Root::new(&dir).unwrap();
        let page = root.scan("", 0, 256).unwrap();
        for (id, mime, codec) in [
            ("song.MP4", "audio/mp4", "aac"),
            ("song.wave", "audio/wav", "pcm"),
        ] {
            let entry = page.entries.iter().find(|entry| entry.id == id).unwrap();
            assert_eq!(entry.metadata.as_ref().unwrap().title, "Fixture Title");
            assert_eq!(entry.codec.as_deref(), Some(codec));
            if codec == "aac" {
                assert!(
                    entry
                        .duration_ms
                        .is_some_and(|ms| (400..=800).contains(&ms)),
                    "{id}: {:?}",
                    entry.duration_ms
                );
            } else {
                assert_eq!(entry.duration_ms, Some(500));
            }
            assert_eq!(root.file(id).unwrap().1, mime);
        }
    }
}
