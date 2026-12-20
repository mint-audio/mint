use mint_bootstrap::{read_password_file, Error};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target"));
        let path = target.join(format!("password_fixture_{}_{}", std::process::id(), nonce));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, data: &[u8], mode: u32) -> PathBuf {
        let path = self.0.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&path)
            .unwrap();
        file.write_all(data).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn password_file_accepts_private_regular_files_only() {
    let fixture = Fixture::new();
    let valid = fixture.file("password", b"secret password\r\n", 0o600);
    let public = fixture.file("public", b"secret password", 0o644);
    fs::set_permissions(&public, fs::Permissions::from_mode(0o644)).unwrap();
    let large = fixture.file("large", &vec![b'x'; 1027], 0o600);
    let empty = fixture.file("empty", b"\r\n", 0o600);
    let invalid_utf8 = fixture.file("invalid", &[0xff], 0o600);
    let nul = fixture.file("nul", b"secret\0", 0o600);
    let overlong = fixture.file("overlong", &vec![b'x'; 1025], 0o600);
    let preserved = fixture.file("preserved", b"secret password \n\r\n", 0o600);
    let mut boundary_bytes = vec![b'x'; 1024];
    boundary_bytes.extend_from_slice(b"\r\n");
    let boundary = fixture.file("boundary", &boundary_bytes, 0o600);
    let link = fixture.0.join("link");
    symlink(&valid, &link).unwrap();
    let dirlink = fixture.0.join("dirlink");
    symlink(&fixture.0, &dirlink).unwrap();
    let fifo = fixture.0.join("fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert_eq!(
        read_password_file(&valid).unwrap().as_str(),
        "secret password"
    );
    assert_eq!(
        read_password_file(&preserved).unwrap().as_str(),
        "secret password \n"
    );
    assert_eq!(read_password_file(&boundary).unwrap().len(), 1024);
    for path in [
        &public,
        &large,
        &empty,
        &invalid_utf8,
        &nul,
        &overlong,
        &link,
        &fifo,
        &fixture.0,
        &dirlink.join("password"),
        &fixture
            .0
            .join("..")
            .join(fixture.0.file_name().unwrap())
            .join("password"),
        &fixture.0.join("missing"),
    ] {
        assert!(matches!(
            read_password_file(path),
            Err(Error::UnsafePasswordFile)
        ));
    }
}
