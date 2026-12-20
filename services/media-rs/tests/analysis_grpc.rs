#![cfg(target_os = "linux")]

#[allow(clippy::result_large_err)]
mod proto {
    tonic::include_proto!("mint.media.v1");
}

use proto::{
    analysis_media_client::AnalysisMediaClient, analysis_original_response::Part,
    media_client::MediaClient, AnalysisOriginalRequest, MediaRoot, ReadFileRequest,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{symlink, MetadataExt},
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tonic::{Code, Status};

struct TestServer {
    child: Child,
    dir: PathBuf,
    address: String,
}

impl TestServer {
    fn new() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::current_dir().unwrap().join(format!(
            "test-analysis-grpc-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("indexed")).unwrap();
        fs::create_dir(dir.join("acquired")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_mint-media"))
            .env("MUSIC_DIR", dir.join("indexed"))
            .env("MEDIA_ACQUIRED_DIR", dir.join("acquired"))
            .env("MEDIA_GRPC_LISTEN", "127.0.0.1:0")
            .env_remove("MEDIA_MP3_CACHE_DIR")
            .env_remove("MEDIA_MP3_FFMPEG")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = format!(
            "http://{}",
            line.trim()
                .strip_prefix("mint-media listening on ")
                .unwrap()
        );
        Self {
            child,
            dir,
            address,
        }
    }

    async fn client(&self) -> AnalysisMediaClient<tonic::transport::Channel> {
        AnalysisMediaClient::connect(self.address.clone())
            .await
            .unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn request(id: &str, root: MediaRoot) -> AnalysisOriginalRequest {
    AnalysisOriginalRequest {
        id: id.into(),
        root: root as i32,
    }
}

async fn stream_error(
    client: &mut AnalysisMediaClient<tonic::transport::Channel>,
    request: AnalysisOriginalRequest,
) -> Status {
    match client.stream_original(request).await {
        Err(status) => status,
        Ok(response) => response.into_inner().message().await.unwrap_err(),
    }
}

#[tokio::test]
async fn fingerprints_roots_confinement_and_legacy_range() {
    let server = TestServer::new();
    let indexed = server.dir.join("indexed");
    let acquired = server.dir.join("acquired");
    fs::write(indexed.join("song.mp3"), b"indexed original").unwrap();
    let timestamp_file = File::open(indexed.join("song.mp3")).unwrap();
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: 1_700_000_000,
            tv_nsec: 123_456_789,
        },
    ];
    assert_eq!(
        unsafe { libc::futimens(timestamp_file.as_raw_fd(), times.as_ptr()) },
        0
    );
    fs::write(acquired.join("song.mp3"), b"acquired").unwrap();
    fs::write(server.dir.join("outside.mp3"), b"secret").unwrap();
    symlink("../outside.mp3", indexed.join("link.mp3")).unwrap();
    symlink("..", indexed.join("linkdir")).unwrap();
    File::create(indexed.join("empty.mp3")).unwrap();
    File::create(indexed.join("large.mp3"))
        .unwrap()
        .set_len(2 * 1024 * 1024 * 1024 + 1)
        .unwrap();
    File::create(indexed.join("limit.mp3"))
        .unwrap()
        .set_len(2 * 1024 * 1024 * 1024)
        .unwrap();
    let mut client = server.client().await;
    assert_eq!(
        client
            .inspect_original(request("limit.mp3", MediaRoot::Indexed))
            .await
            .unwrap()
            .into_inner()
            .size_bytes,
        2 * 1024 * 1024 * 1024
    );
    for (root, path, expected) in [
        (
            MediaRoot::Indexed,
            indexed.join("song.mp3"),
            b"indexed original".as_slice(),
        ),
        (
            MediaRoot::Acquired,
            acquired.join("song.mp3"),
            b"acquired".as_slice(),
        ),
    ] {
        let req = request("song.mp3", root);
        let inspected = client
            .inspect_original(req.clone())
            .await
            .unwrap()
            .into_inner();
        let mut stream = client
            .stream_original(req.clone())
            .await
            .unwrap()
            .into_inner();
        let header = match stream.message().await.unwrap().unwrap().part.unwrap() {
            Part::Header(header) => header,
            _ => panic!("missing header"),
        };
        let metadata = fs::metadata(path).unwrap();
        assert_eq!(header, inspected);
        assert_eq!(header.size_bytes, metadata.len());
        assert_eq!(header.mtime_seconds, metadata.mtime());
        assert_eq!(header.mtime_nanos, metadata.mtime_nsec() as u32);
        assert_eq!(header.identity_token.len(), 33);
        assert_eq!(header.identity_token[0], 1);
        if root == MediaRoot::Indexed {
            assert_eq!(header.mtime_nanos, 123_456_789);
        }
        assert_eq!(
            header.mtime_ms,
            metadata.mtime() as f64 * 1000.0 + metadata.mtime_nsec() as f64 / 1e6
        );
        let mut bytes = Vec::new();
        while let Some(message) = stream.message().await.unwrap() {
            match message.part.unwrap() {
                Part::Data(data) => bytes.extend(data),
                _ => panic!("duplicate header"),
            }
        }
        assert_eq!(bytes, expected);
        assert_eq!(
            client.inspect_original(req).await.unwrap().into_inner(),
            header
        );
    }
    for id in [
        "../outside.mp3",
        "/outside.mp3",
        "link.mp3",
        "linkdir/outside.mp3",
        "x/../song.mp3",
        "empty.mp3",
        "large.mp3",
        "missing.mp3",
    ] {
        let req = request(id, MediaRoot::Indexed);
        assert!(client.inspect_original(req.clone()).await.is_err(), "{id}");
        let status = stream_error(&mut client, req).await;
        assert_ne!(status.code(), Code::Ok, "{id}");
        assert!(!status.message().contains(server.dir.to_str().unwrap()));
    }
    let mut invalid_root = request("song.mp3", MediaRoot::Indexed);
    invalid_root.root = 99;
    assert_eq!(
        client
            .inspect_original(invalid_root)
            .await
            .unwrap_err()
            .code(),
        Code::InvalidArgument
    );

    let mut legacy = MediaClient::connect(server.address.clone()).await.unwrap();
    let mut stream = legacy
        .read_file(ReadFileRequest {
            id: "song.mp3".into(),
            offset: 2,
            length: Some(5),
            http: None,
            root: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(matches!(
        stream.message().await.unwrap().unwrap().part,
        Some(proto::read_file_response::Part::Header(_))
    ));
    assert!(
        matches!(stream.message().await.unwrap().unwrap().part, Some(proto::read_file_response::Part::Data(data)) if data == b"dexed")
    );
    assert!(stream.message().await.unwrap().is_none());
}

#[tokio::test]
async fn changed_transfer_and_recheck_reject_stale_fingerprint() {
    let server = TestServer::new();
    let path = server.dir.join("indexed/large.mp3");
    let file = File::create(&path).unwrap();
    file.set_len(128 * 1024 * 1024).unwrap();
    let mut client = server.client().await;
    let req = request("large.mp3", MediaRoot::Indexed);
    let mut stream = client
        .stream_original(req.clone())
        .await
        .unwrap()
        .into_inner();
    let header = match stream.message().await.unwrap().unwrap().part.unwrap() {
        Part::Header(header) => header,
        _ => panic!("missing header"),
    };
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(1)
        .unwrap();
    let status = loop {
        match stream.message().await {
            Ok(Some(_)) => continue,
            Err(error) => break error,
            Ok(None) => panic!("changed stream succeeded"),
        }
    };
    assert_eq!(status.code(), Code::DataLoss);
    assert_ne!(
        client.inspect_original(req).await.unwrap().into_inner(),
        header
    );
}

#[tokio::test]
async fn same_size_edit_with_restored_mtime_fails_active_stream() {
    let server = TestServer::new();
    let path = server.dir.join("indexed/large.mp3");
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    file.set_len(512 * 1024 * 1024).unwrap();
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: 1_700_000_000,
            tv_nsec: 123_456_789,
        },
    ];
    assert_eq!(
        unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) },
        0
    );
    let mut client = server.client().await;
    let req = request("large.mp3", MediaRoot::Indexed);
    let mut stream = client
        .stream_original(req.clone())
        .await
        .unwrap()
        .into_inner();
    let header = match stream.message().await.unwrap().unwrap().part.unwrap() {
        Part::Header(header) => header,
        _ => panic!("missing header"),
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    (&file).write_all(b"changed").unwrap();
    assert_eq!(
        unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) },
        0
    );
    let inspected = client.inspect_original(req).await.unwrap().into_inner();
    assert_eq!(inspected.size_bytes, header.size_bytes);
    assert_eq!(inspected.mtime_seconds, header.mtime_seconds);
    assert_eq!(inspected.mtime_nanos, header.mtime_nanos);
    assert_eq!(inspected.mtime_ms, header.mtime_ms);
    assert_ne!(inspected.identity_token, header.identity_token);
    loop {
        match stream.message().await {
            Ok(Some(_)) => (),
            Err(error) => {
                assert_eq!(error.code(), Code::DataLoss);
                break;
            }
            Ok(None) => panic!("changed stream succeeded"),
        }
    }
}

#[tokio::test]
async fn same_size_same_mtime_replacement_changes_identity() {
    let server = TestServer::new();
    let path = server.dir.join("indexed/song.mp3");
    let next = server.dir.join("indexed/next.mp3");
    fs::write(&path, b"original").unwrap();
    fs::write(&next, b"replaced").unwrap();
    let original = File::open(&path).unwrap();
    let replacement = File::open(&next).unwrap();
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: 1_700_000_000,
            tv_nsec: 123_456_789,
        },
    ];
    for file in [&original, &replacement] {
        assert_eq!(
            unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) },
            0
        );
    }

    let mut client = server.client().await;
    let req = request("song.mp3", MediaRoot::Indexed);
    let mut stream = client
        .stream_original(req.clone())
        .await
        .unwrap()
        .into_inner();
    let header = match stream.message().await.unwrap().unwrap().part.unwrap() {
        Part::Header(header) => header,
        _ => panic!("missing header"),
    };
    let mut bytes = Vec::new();
    while let Some(message) = stream.message().await.unwrap() {
        match message.part.unwrap() {
            Part::Data(data) => bytes.extend(data),
            _ => panic!("duplicate header"),
        }
    }
    assert_eq!(bytes, b"original");
    fs::rename(&next, &path).unwrap();
    let current = client.inspect_original(req).await.unwrap().into_inner();
    assert_eq!(current.size_bytes, header.size_bytes);
    assert_eq!(current.mtime_seconds, header.mtime_seconds);
    assert_eq!(current.mtime_nanos, header.mtime_nanos);
    assert_eq!(current.mtime_ms, header.mtime_ms);
    assert_ne!(
        original.metadata().unwrap().ino(),
        replacement.metadata().unwrap().ino()
    );
    assert_ne!(current.identity_token, header.identity_token);
}

#[tokio::test]
async fn parallel_admission_and_disconnect_release_slots() {
    let server = TestServer::new();
    let path = server.dir.join("indexed/large.mp3");
    File::create(path)
        .unwrap()
        .set_len(512 * 1024 * 1024)
        .unwrap();
    let mut client = server.client().await;
    let req = request("large.mp3", MediaRoot::Indexed);
    let mut streams = Vec::new();
    for _ in 0..8 {
        let mut stream_client = server.client().await;
        let mut stream = tokio::time::timeout(
            Duration::from_secs(10),
            stream_client.stream_original(req.clone()),
        )
        .await
        .unwrap()
        .unwrap()
        .into_inner();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(10), stream.message())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .part,
            Some(Part::Header(_))
        ));
        streams.push(stream);
    }
    assert_eq!(
        client
            .inspect_original(req.clone())
            .await
            .unwrap_err()
            .code(),
        Code::ResourceExhausted
    );
    drop(streams);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match client.inspect_original(req.clone()).await {
                Ok(_) => break,
                Err(status) if status.code() == Code::ResourceExhausted => {
                    tokio::time::sleep(Duration::from_millis(20)).await
                }
                Err(status) => panic!("{status}"),
            }
        }
    })
    .await
    .expect("disconnect did not release slots");
}

#[tokio::test]
async fn replacement_after_open_never_serves_replacement_bytes() {
    let server = TestServer::new();
    let path = server.dir.join("indexed/song.mp3");
    let mut file = File::create(&path).unwrap();
    file.write_all(&vec![1; 16 * 1024 * 1024]).unwrap();
    let mut client = server.client().await;
    let req = request("song.mp3", MediaRoot::Indexed);
    let mut stream = client
        .stream_original(req.clone())
        .await
        .unwrap()
        .into_inner();
    let header = match stream.message().await.unwrap().unwrap().part.unwrap() {
        Part::Header(header) => header,
        _ => panic!("missing header"),
    };
    fs::rename(&path, server.dir.join("indexed/old.mp3")).unwrap();
    fs::write(&path, b"replacement").unwrap();
    loop {
        match stream.message().await {
            Ok(Some(message)) => match message.part.unwrap() {
                Part::Data(data) => assert!(data.iter().all(|byte| *byte == 1)),
                _ => panic!("duplicate header"),
            },
            Ok(None) => break,
            Err(status) => {
                assert_eq!(status.code(), Code::DataLoss);
                break;
            }
        }
    }
    assert_ne!(
        client.inspect_original(req).await.unwrap().into_inner(),
        header
    );
}
