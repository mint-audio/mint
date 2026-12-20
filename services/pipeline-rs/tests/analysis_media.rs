#![cfg(target_os = "linux")]

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::SocketAddr,
    os::{
        fd::AsRawFd,
        unix::fs::{symlink, DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    pin::Pin,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::Stream;
use mint_pipeline_index::{
    analysis_media::{AnalysisMedia, MAX_ORIGINAL_BYTES},
    proto::{
        analysis_media_client::AnalysisMediaClient,
        analysis_media_server::{AnalysisMedia as AnalysisMediaService, AnalysisMediaServer},
        analysis_original_response::Part,
        AnalysisOriginalFingerprint, AnalysisOriginalRequest, AnalysisOriginalResponse, MediaRoot,
    },
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, Notify},
    time::{timeout, Instant},
};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{transport::Server, Request, Response, Status};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::current_dir().unwrap().join(format!(
            "test-analysis-media-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn child(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn fingerprint(size_bytes: u64) -> AnalysisOriginalFingerprint {
    let mtime_seconds = 1_700_000_000;
    let mtime_nanos = 123_456_789;
    AnalysisOriginalFingerprint {
        size_bytes,
        mtime_seconds,
        mtime_nanos,
        mtime_ms: mtime_seconds as f64 * 1000.0 + f64::from(mtime_nanos) / 1_000_000.0,
        identity_token: vec![1; 33],
    }
}

#[allow(clippy::result_large_err)]
fn header(fingerprint: AnalysisOriginalFingerprint) -> Result<AnalysisOriginalResponse, Status> {
    Ok(AnalysisOriginalResponse {
        part: Some(Part::Header(fingerprint)),
    })
}

#[allow(clippy::result_large_err)]
fn data(bytes: impl Into<Vec<u8>>) -> Result<AnalysisOriginalResponse, Status> {
    Ok(AnalysisOriginalResponse {
        part: Some(Part::Data(bytes.into())),
    })
}

#[derive(Default)]
struct MockState {
    calls: Mutex<Vec<(String, i32)>>,
    inspected: Mutex<Option<AnalysisOriginalFingerprint>>,
    started: Notify,
    disconnected: Notify,
}

#[derive(Clone)]
struct MockService(Arc<MockState>);

#[tonic::async_trait]
impl AnalysisMediaService for MockService {
    type StreamOriginalStream =
        Pin<Box<dyn Stream<Item = Result<AnalysisOriginalResponse, Status>> + Send>>;

    async fn inspect_original(
        &self,
        request: Request<AnalysisOriginalRequest>,
    ) -> Result<Response<AnalysisOriginalFingerprint>, Status> {
        let request = request.into_inner();
        self.0
            .calls
            .lock()
            .unwrap()
            .push((request.id.clone(), request.root));
        if request.id == "inspect-timeout.mp3" {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        if request.id == "error.mp3" {
            return Err(Status::not_found("/private/path credential"));
        }
        let fingerprint = self
            .0
            .inspected
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| fingerprint(6));
        Ok(Response::new(fingerprint))
    }

    async fn stream_original(
        &self,
        request: Request<AnalysisOriginalRequest>,
    ) -> Result<Response<Self::StreamOriginalStream>, Status> {
        let request = request.into_inner();
        self.0
            .calls
            .lock()
            .unwrap()
            .push((request.id.clone(), request.root));
        if request.id == "error.mp3" {
            return Err(Status::not_found("/private/path credential"));
        }
        if request.id == "stall.mp3" {
            let (tx, rx) = mpsc::channel(1);
            let state = self.0.clone();
            tokio::spawn(async move {
                if tx.send(header(fingerprint(6))).await.is_err()
                    || tx.send(data(b"ab".to_vec())).await.is_err()
                {
                    return;
                }
                state.started.notify_one();
                tx.closed().await;
                state.disconnected.notify_one();
            });
            return Ok(Response::new(Box::pin(ReceiverStream::new(rx))));
        }
        let messages = match request.id.as_str() {
            "valid.mp3" => vec![
                header(fingerprint(6)),
                data(b"ab".to_vec()),
                data(b"cdef".to_vec()),
            ],
            "missing.mp3" => vec![],
            "data-first.mp3" => vec![data(b"abc".to_vec())],
            "empty-part.mp3" => vec![Ok(AnalysisOriginalResponse { part: None })],
            "duplicate.mp3" => vec![
                header(fingerprint(3)),
                data(b"abc".to_vec()),
                header(fingerprint(3)),
            ],
            "partial.mp3" => vec![header(fingerprint(4)), data(b"abc".to_vec())],
            "stream-error.mp3" => vec![
                header(fingerprint(3)),
                data(b"abc".to_vec()),
                Err(Status::data_loss("/private/path credential")),
            ],
            "overrun.mp3" => vec![header(fingerprint(2)), data(b"abc".to_vec())],
            "empty-data.mp3" => vec![header(fingerprint(3)), data(Vec::new())],
            "large-data.mp3" => vec![header(fingerprint(65_537)), data(vec![1; 65_537])],
            "oversize-message.mp3" => vec![header(fingerprint(100_000)), data(vec![1; 100_000])],
            "zero.mp3" => vec![header(fingerprint(0))],
            "oversize.mp3" => vec![header(fingerprint(MAX_ORIGINAL_BYTES + 1))],
            "bad-nanos.mp3" => {
                let mut value = fingerprint(1);
                value.mtime_nanos = 1_000_000_000;
                vec![header(value)]
            }
            "bad-ms.mp3" => {
                let mut value = fingerprint(1);
                value.mtime_ms += 1.0;
                vec![header(value)]
            }
            "nan.mp3" => {
                let mut value = fingerprint(1);
                value.mtime_ms = f64::NAN;
                vec![header(value)]
            }
            "missing-identity.mp3" => {
                let mut value = fingerprint(1);
                value.identity_token.clear();
                vec![header(value)]
            }
            "short-identity.mp3" => {
                let mut value = fingerprint(1);
                value.identity_token.pop();
                vec![header(value)]
            }
            "unknown-identity.mp3" => {
                let mut value = fingerprint(1);
                value.identity_token[0] = 2;
                vec![header(value)]
            }
            _ => return Err(Status::not_found("mock missing")),
        };
        Ok(Response::new(Box::pin(tokio_stream::iter(messages))))
    }
}

struct MockServer {
    state: Arc<MockState>,
    address: String,
    task: tokio::task::JoinHandle<()>,
}

impl MockServer {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(MockState::default());
        let service = MockService(state.clone());
        let task = tokio::spawn(async move {
            Server::builder()
                .add_service(AnalysisMediaServer::new(service))
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });
        Self {
            state,
            address,
            task,
        }
    }

    async fn client(&self, dir: &Path, max_bytes: u64, slots: usize) -> AnalysisMedia {
        let grpc = AnalysisMediaClient::connect(self.address.clone())
            .await
            .unwrap();
        AnalysisMedia::new(grpc, dir, max_bytes, slots).unwrap()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn scratch_descriptors(dir: &Path) -> usize {
    fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
        .filter(|path| path.starts_with(dir))
        .count()
}

fn scratch_has_data(dir: &Path) -> bool {
    fs::read_dir("/proc/self/fd").unwrap().any(|entry| {
        let Ok(entry) = entry else { return false };
        let Ok(target) = fs::read_link(entry.path()) else {
            return false;
        };
        target.starts_with(dir)
            && fs::metadata(entry.path())
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
    })
}

async fn wait_for_cleanup(dir: &Path) {
    timeout(Duration::from_secs(5), async {
        while scratch_descriptors(dir) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("scratch descriptor retained after cancellation");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[tokio::test]
async fn complete_download_is_unnamed_seekable_and_rechecked() {
    let dir = TestDir::new();
    let scratch = dir.child("scratch");
    let server = MockServer::new().await;
    let client = server.client(&scratch, 6, 2).await;
    let mut result = client
        .download(MediaRoot::Acquired, "valid.mp3", deadline())
        .await
        .unwrap();
    let metadata = result.file.metadata().unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    assert_eq!(metadata.nlink(), 0);
    assert_eq!(metadata.len(), 6);
    assert_eq!(scratch_descriptors(&scratch), 1);
    assert!(result.file.write_all(b"mutation").is_err());
    let mut contents = Vec::new();
    result.file.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, b"abcdef");
    result.file.seek(SeekFrom::Start(2)).unwrap();
    let mut suffix = Vec::new();
    result.file.read_to_end(&mut suffix).unwrap();
    assert_eq!(suffix, b"cdef");
    assert_eq!(result.fingerprint, fingerprint(6));
    assert!(client
        .matches_current(
            MediaRoot::Acquired,
            "valid.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    {
        let mut changed = fingerprint(6);
        changed.mtime_nanos += 1;
        changed.mtime_ms =
            changed.mtime_seconds as f64 * 1000.0 + f64::from(changed.mtime_nanos) / 1e6;
        *server.state.inspected.lock().unwrap() = Some(changed);
    }
    assert!(!client
        .matches_current(
            MediaRoot::Acquired,
            "valid.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    *server.state.inspected.lock().unwrap() = Some(fingerprint(5));
    assert!(!client
        .matches_current(
            MediaRoot::Acquired,
            "valid.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    let mut changed = fingerprint(6);
    changed.identity_token[32] ^= 1;
    *server.state.inspected.lock().unwrap() = Some(changed);
    assert!(!client
        .matches_current(
            MediaRoot::Acquired,
            "valid.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    let calls = server.state.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 5);
    assert!(calls
        .iter()
        .all(|(id, root)| id == "valid.mp3" && *root == MediaRoot::Acquired as i32));
    drop(result);
    wait_for_cleanup(&scratch).await;
}

#[tokio::test]
async fn invalid_protocol_never_returns_or_leaks_a_file() {
    let dir = TestDir::new();
    let scratch = dir.child("scratch");
    let server = MockServer::new().await;
    let client = server.client(&scratch, MAX_ORIGINAL_BYTES, 2).await;
    for id in [
        "missing.mp3",
        "data-first.mp3",
        "empty-part.mp3",
        "duplicate.mp3",
        "partial.mp3",
        "stream-error.mp3",
        "overrun.mp3",
        "empty-data.mp3",
        "large-data.mp3",
        "oversize-message.mp3",
        "zero.mp3",
        "oversize.mp3",
        "bad-nanos.mp3",
        "bad-ms.mp3",
        "nan.mp3",
        "missing-identity.mp3",
        "short-identity.mp3",
        "unknown-identity.mp3",
        "error.mp3",
    ] {
        let error = client
            .download(MediaRoot::Indexed, id, deadline())
            .await
            .err()
            .expect("invalid protocol accepted");
        assert!(!error.to_string().contains("/private/path"));
        assert!(!error.to_string().contains("credential"));
        wait_for_cleanup(&scratch).await;
    }
    let small_client = server.client(&scratch, 5, 1).await;
    assert!(small_client
        .download(MediaRoot::Indexed, "valid.mp3", deadline())
        .await
        .is_err());
    wait_for_cleanup(&scratch).await;
    let mut bad = fingerprint(6);
    bad.mtime_ms = f64::NAN;
    assert!(client
        .matches_current(MediaRoot::Indexed, "valid.mp3", &bad, deadline())
        .await
        .is_err());
    for token in [Vec::new(), vec![1; 32], vec![2; 33]] {
        let mut bad = fingerprint(6);
        bad.identity_token = token;
        *server.state.inspected.lock().unwrap() = Some(bad);
        assert!(client
            .matches_current(MediaRoot::Indexed, "valid.mp3", &fingerprint(6), deadline())
            .await
            .is_err());
    }
    let error = client
        .matches_current(MediaRoot::Indexed, "error.mp3", &fingerprint(6), deadline())
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("/private/path"));
}

#[tokio::test]
async fn cancellation_deadline_and_slots_cleanup_the_unnamed_file() {
    let dir = TestDir::new();
    let scratch = dir.child("scratch");
    let server = MockServer::new().await;
    let client = server.client(&scratch, 6, 1).await;
    let running = client.clone();
    let task = tokio::spawn(async move {
        running
            .download(MediaRoot::Indexed, "stall.mp3", deadline())
            .await
    });
    timeout(Duration::from_secs(5), server.state.started.notified())
        .await
        .unwrap();
    assert_eq!(scratch_descriptors(&scratch), 1);
    assert!(client
        .download(MediaRoot::Indexed, "valid.mp3", deadline())
        .await
        .is_err());
    assert!(client
        .matches_current(MediaRoot::Indexed, "valid.mp3", &fingerprint(6), deadline())
        .await
        .is_err());
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    timeout(Duration::from_secs(5), server.state.disconnected.notified())
        .await
        .unwrap();
    wait_for_cleanup(&scratch).await;

    let running = client.clone();
    let task = tokio::spawn(async move {
        running
            .download(
                MediaRoot::Indexed,
                "stall.mp3",
                Instant::now() + Duration::from_secs(1),
            )
            .await
    });
    timeout(Duration::from_secs(5), server.state.started.notified())
        .await
        .unwrap();
    let error = task.await.unwrap().err().unwrap();
    assert!(error.to_string().contains("deadline"));
    timeout(Duration::from_secs(5), server.state.disconnected.notified())
        .await
        .unwrap();
    wait_for_cleanup(&scratch).await;
    assert!(client
        .matches_current(
            MediaRoot::Indexed,
            "inspect-timeout.mp3",
            &fingerprint(6),
            Instant::now() + Duration::from_millis(100)
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("deadline"));
    assert!(client
        .download(MediaRoot::Indexed, "valid.mp3", Instant::now())
        .await
        .err()
        .unwrap()
        .to_string()
        .contains("deadline"));
    let result = client
        .download(MediaRoot::Indexed, "valid.mp3", deadline())
        .await
        .unwrap();
    drop(result);
    wait_for_cleanup(&scratch).await;
}

#[tokio::test]
async fn validates_identifiers_limits_and_scratch_directory_without_fallback() {
    let dir = TestDir::new();
    let scratch = dir.child("scratch");
    let server = MockServer::new().await;
    let client = server.client(&scratch, 10, 1).await;
    for id in [
        "",
        "/valid.mp3",
        "../valid.mp3",
        "x/../valid.mp3",
        "x//valid.mp3",
        "./valid.mp3",
        "x\\valid.mp3",
        "x/\0.mp3",
    ] {
        assert!(client
            .download(MediaRoot::Acquired, id, deadline())
            .await
            .is_err());
        assert!(client
            .matches_current(MediaRoot::Acquired, id, &fingerprint(6), deadline())
            .await
            .is_err());
    }
    assert!(client
        .download(MediaRoot::Acquired, &"a".repeat(4097), deadline())
        .await
        .is_err());
    assert!(server.state.calls.lock().unwrap().is_empty());
    let grpc = AnalysisMediaClient::connect(server.address.clone())
        .await
        .unwrap();
    for (bytes, slots) in [(0, 1), (MAX_ORIGINAL_BYTES + 1, 1), (1, 0), (1, 129)] {
        assert!(AnalysisMedia::new(grpc.clone(), &scratch, bytes, slots).is_err());
    }
    assert!(AnalysisMedia::new(grpc.clone(), "relative-scratch", 1, 1).is_err());
    assert!(AnalysisMedia::new(grpc.clone(), scratch.join("../scratch"), 1, 1).is_err());
    let link = dir.0.join("scratch-link");
    symlink(&scratch, &link).unwrap();
    let linked = AnalysisMedia::new(grpc, &link, 10, 1).unwrap();
    assert!(linked
        .download(MediaRoot::Indexed, "valid.mp3", deadline())
        .await
        .is_err());
    assert!(server.state.calls.lock().unwrap().is_empty());
    wait_for_cleanup(&scratch).await;
}

struct MediaProcess {
    child: Child,
    address: String,
}

impl MediaProcess {
    fn start(binary: &Path, indexed: &Path, acquired: &Path) -> Self {
        let child = Command::new(binary)
            .env_clear()
            .env("MUSIC_DIR", indexed)
            .env("MEDIA_ACQUIRED_DIR", acquired)
            .env("MEDIA_GRPC_LISTEN", "127.0.0.1:0")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start task-owned media process");
        let mut process = Self {
            child,
            address: String::new(),
        };
        let stdout = process.child.stdout.take().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = sender.send(result);
        });
        let line = match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(line)) => line,
            _ => panic!("task-owned media process did not become ready"),
        };
        let address: SocketAddr = line
            .trim()
            .strip_prefix("mint-media listening on ")
            .unwrap()
            .parse()
            .unwrap();
        assert!(address.ip().is_loopback());
        process.address = format!("http://{address}");
        process
    }
}

impl Drop for MediaProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn set_mtime(file: &File, seconds: i64, nanos: i64) {
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: seconds,
            tv_nsec: nanos,
        },
    ];
    assert_eq!(
        unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) },
        0
    );
}

#[tokio::test]
#[ignore = "requires PIPELINE_TEST_MEDIA_BINARY pointing to a freshly built media binary"]
async fn real_private_media_process() {
    let binary = PathBuf::from(
        std::env::var_os("PIPELINE_TEST_MEDIA_BINARY").expect("set PIPELINE_TEST_MEDIA_BINARY"),
    );
    assert!(binary.is_absolute());
    let dir = TestDir::new();
    let indexed = dir.child("indexed");
    let acquired = dir.child("acquired");
    let scratch = dir.child("scratch");
    let original = indexed.join("song.mp3");
    fs::write(&original, b"indexed original").unwrap();
    let source = File::open(&original).unwrap();
    set_mtime(&source, 1_700_000_000, 123_456_789);
    fs::write(acquired.join("song.mp3"), b"acquired").unwrap();
    fs::write(indexed.join("indexed-only.mp3"), b"indexed").unwrap();
    fs::write(dir.0.join("outside.mp3"), b"private").unwrap();
    symlink("../outside.mp3", indexed.join("link.mp3")).unwrap();
    symlink("..", indexed.join("linkdir")).unwrap();
    File::create(indexed.join("empty.mp3")).unwrap();
    File::create(indexed.join("huge.mp3"))
        .unwrap()
        .set_len(MAX_ORIGINAL_BYTES + 1)
        .unwrap();
    let server = MediaProcess::start(&binary, &indexed, &acquired);
    let grpc = timeout(
        Duration::from_secs(5),
        AnalysisMediaClient::connect(server.address.clone()),
    )
    .await
    .unwrap()
    .unwrap();
    let client = AnalysisMedia::new(grpc.clone(), &scratch, 1024, 2).unwrap();
    let mut result = client
        .download(MediaRoot::Indexed, "song.mp3", deadline())
        .await
        .unwrap();
    let stat = source.metadata().unwrap();
    assert_eq!(result.fingerprint.size_bytes, stat.len());
    assert_eq!(result.fingerprint.mtime_seconds, stat.mtime());
    assert_eq!(result.fingerprint.mtime_nanos, stat.mtime_nsec() as u32);
    assert_eq!(
        result.fingerprint.mtime_ms,
        stat.mtime() as f64 * 1000.0 + stat.mtime_nsec() as f64 / 1e6
    );
    if let Some(node) = std::env::var_os("PIPELINE_TEST_NODE_BINARY") {
        let output = Command::new(node)
            .env_clear()
            .args([
                "-e",
                "process.stdout.write(String(require('node:fs').statSync(process.argv[1]).mtimeMs))",
            ])
            .arg(&original)
            .output()
            .unwrap();
        assert!(output.status.success());
        let node_mtime: f64 = std::str::from_utf8(&output.stdout)
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(result.fingerprint.mtime_ms, node_mtime);
    }
    assert_eq!(
        result.file.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut bytes = Vec::new();
    result.file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"indexed original");
    assert!(client
        .matches_current(
            MediaRoot::Indexed,
            "song.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    set_mtime(&source, 1_700_000_001, 123_456_789);
    assert!(!client
        .matches_current(
            MediaRoot::Indexed,
            "song.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    set_mtime(&source, 1_700_000_000, 123_456_789);
    let mut acquired_result = client
        .download(MediaRoot::Acquired, "song.mp3", deadline())
        .await
        .unwrap();
    let mut acquired_bytes = Vec::new();
    acquired_result
        .file
        .read_to_end(&mut acquired_bytes)
        .unwrap();
    assert_eq!(acquired_bytes, b"acquired");
    drop(acquired_result);

    for id in [
        "../outside.mp3",
        "/outside.mp3",
        "link.mp3",
        "linkdir/outside.mp3",
        "empty.mp3",
        "huge.mp3",
        "missing.mp3",
    ] {
        let error = client
            .download(MediaRoot::Indexed, id, deadline())
            .await
            .err()
            .expect("invalid source accepted");
        assert!(!error.to_string().contains(dir.0.to_str().unwrap()));
    }
    assert!(client
        .download(MediaRoot::Acquired, "indexed-only.mp3", deadline())
        .await
        .is_err());
    let small = AnalysisMedia::new(grpc.clone(), &scratch, 5, 1).unwrap();
    assert!(small
        .download(MediaRoot::Indexed, "song.mp3", deadline())
        .await
        .is_err());

    fs::write(&original, b"changed size").unwrap();
    assert!(!client
        .matches_current(
            MediaRoot::Indexed,
            "song.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    fs::remove_file(&original).unwrap();
    assert!(client
        .matches_current(
            MediaRoot::Indexed,
            "song.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .is_err());
    let mut replacement = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&original)
        .unwrap();
    replacement.write_all(b"DIFFERENT BYTES!").unwrap();
    set_mtime(
        &replacement,
        result.fingerprint.mtime_seconds,
        i64::from(result.fingerprint.mtime_nanos),
    );
    let replacement_stat = replacement.metadata().unwrap();
    assert_eq!(replacement_stat.len(), result.fingerprint.size_bytes);
    assert_eq!(replacement_stat.mtime(), result.fingerprint.mtime_seconds);
    assert_eq!(
        replacement_stat.mtime_nsec(),
        i64::from(result.fingerprint.mtime_nanos)
    );
    assert!(!client
        .matches_current(
            MediaRoot::Indexed,
            "song.mp3",
            &result.fingerprint,
            deadline()
        )
        .await
        .unwrap());
    drop(result);
    wait_for_cleanup(&scratch).await;

    let changing = File::create(indexed.join("changing.mp3")).unwrap();
    changing.set_len(256 * 1024 * 1024).unwrap();
    let changing_scratch = dir.child("changing-scratch");
    let changing_client =
        AnalysisMedia::new(grpc, &changing_scratch, MAX_ORIGINAL_BYTES, 1).unwrap();
    let task = tokio::spawn(async move {
        changing_client
            .download(MediaRoot::Indexed, "changing.mp3", deadline())
            .await
    });
    timeout(Duration::from_secs(5), async {
        while !scratch_has_data(&changing_scratch) {
            assert!(!task.is_finished(), "transfer ended before source mutation");
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    changing.set_len(1).unwrap();
    let error = timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .err()
        .expect("changed source accepted");
    assert_eq!(error.to_string(), "analysis original stream failed");
    wait_for_cleanup(&changing_scratch).await;
}
