#[cfg(not(target_os = "linux"))]
compile_error!("mint-media requires Linux descriptor-relative filesystem APIs");

#[allow(clippy::result_large_err)]
mod analysis;
mod files;
mod metadata;
#[allow(clippy::result_large_err)]
mod transcode;

use mint_media::proto;
use proto::{
    analysis_media_server::{AnalysisMedia, AnalysisMediaServer},
    media_client::MediaClient,
    media_server::{Media, MediaServer},
    read_file_response::Part,
    AnalysisOriginalFingerprint, AnalysisOriginalRequest, AnalysisOriginalResponse,
    ConvertedFormat, FileHeader, HealthRequest, HealthResponse, LibraryEntry, MediaRoot,
    ReadArtworkRequest, ReadArtworkResponse, ReadFileRequest, ReadFileResponse, ReadMp3Request,
    ScanLibraryRequest,
};
use std::{net::SocketAddr, pin::Pin, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::Semaphore,
};
use tonic::{transport::Server, Request, Response, Status};

#[derive(Clone)]
struct Service {
    root: files::Root,
    acquired: Option<files::Root>,
    scans: Arc<Semaphore>,
    reads: Arc<Semaphore>,
    artwork: Arc<Semaphore>,
    analysis: Arc<Semaphore>,
    transcode: Option<Arc<transcode::Converter>>,
}

impl Service {
    fn new(root: files::Root, max_scans: usize, max_reads: usize) -> Self {
        Self {
            root,
            acquired: None,
            scans: Arc::new(Semaphore::new(max_scans)),
            reads: Arc::new(Semaphore::new(max_reads)),
            artwork: Arc::new(Semaphore::new(4)),
            analysis: Arc::new(Semaphore::new(8)),
            transcode: None,
        }
    }

    #[allow(clippy::result_large_err)]
    fn select_root(&self, value: i32) -> Result<(files::Root, MediaRoot), Status> {
        let kind = MediaRoot::try_from(value)
            .map_err(|_| Status::invalid_argument("invalid media root selector"))?;
        let root = match kind {
            MediaRoot::Indexed => self.root.clone(),
            MediaRoot::Acquired => self.acquired.clone().ok_or_else(|| {
                Status::failed_precondition("acquired media root is not configured")
            })?,
        };
        Ok((root, kind))
    }
}

#[tonic::async_trait]
impl AnalysisMedia for Service {
    type StreamOriginalStream = Pin<
        Box<
            dyn tokio_stream::Stream<Item = Result<AnalysisOriginalResponse, Status>>
                + Send
                + 'static,
        >,
    >;

    async fn inspect_original(
        &self,
        request: Request<AnalysisOriginalRequest>,
    ) -> Result<Response<AnalysisOriginalFingerprint>, Status> {
        let request = request.into_inner();
        let (root, _) = self.select_root(request.root)?;
        if request.id.len() > 4096 {
            return Err(Status::invalid_argument("invalid identifier"));
        }
        let permit = self
            .analysis
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("analysis media service is busy"))?;
        Ok(Response::new(
            analysis::inspect(root, request.id, permit).await?,
        ))
    }

    async fn stream_original(
        &self,
        request: Request<AnalysisOriginalRequest>,
    ) -> Result<Response<Self::StreamOriginalStream>, Status> {
        let request = request.into_inner();
        let (root, _) = self.select_root(request.root)?;
        if request.id.len() > 4096 {
            return Err(Status::invalid_argument("invalid identifier"));
        }
        let permit = self
            .analysis
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("analysis media service is busy"))?;
        Ok(Response::new(Box::pin(analysis::stream(
            root, request.id, permit,
        ))))
    }
}

fn file_error(error: std::io::Error) -> Status {
    match error.kind() {
        std::io::ErrorKind::InvalidInput => {
            Status::invalid_argument("invalid identifier, cursor, or range")
        }
        std::io::ErrorKind::NotFound => Status::not_found("media entry not found"),
        std::io::ErrorKind::PermissionDenied => {
            Status::permission_denied("media entry is not readable")
        }
        _ => Status::failed_precondition("media entry cannot be accessed"),
    }
}

#[tonic::async_trait]
impl Media for Service {
    async fn health(&self, _: Request<HealthRequest>) -> Result<Response<HealthResponse>, Status> {
        Ok(Response::new(HealthResponse { ready: true }))
    }

    async fn read_artwork(
        &self,
        request: Request<ReadArtworkRequest>,
    ) -> Result<Response<ReadArtworkResponse>, Status> {
        let request = request.into_inner();
        let (root, _) = self.select_root(request.root)?;
        let permit = self
            .artwork
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("media artwork service is busy"))?;
        let id = request.id;
        let image = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let (mut file, _) = root.file(&id)?;
            metadata::artwork(&mut file)
        })
        .await
        .map_err(|_| Status::internal("artwork read failed"))?
        .map_err(file_error)?;
        let (data, content_type) = image.unwrap_or_default();
        Ok(Response::new(ReadArtworkResponse { data, content_type }))
    }

    type ScanLibraryStream =
        Pin<Box<dyn tokio_stream::Stream<Item = Result<LibraryEntry, Status>> + Send + 'static>>;

    async fn scan_library(
        &self,
        _: Request<ScanLibraryRequest>,
    ) -> Result<Response<Self::ScanLibraryStream>, Status> {
        let permit = Arc::new(
            self.scans
                .clone()
                .try_acquire_owned()
                .map_err(|_| Status::resource_exhausted("media service is busy"))?,
        );
        let root = self.root.clone();
        let stream = async_stream::try_stream! {
            struct Frame {
                id: String,
                cursor: u64,
                started: bool,
                children: Vec<String>,
            }
            let mut stack = vec![Frame { id: String::new(), cursor: 0, started: false, children: Vec::new() }];
            while let Some(frame) = stack.last_mut() {
                if let Some(name) = frame.children.pop() {
                    let id = if frame.id.is_empty() { name } else { format!("{}/{name}", frame.id) };
                    stack.push(Frame { id, cursor: 0, started: false, children: Vec::new() });
                    continue;
                }
                if frame.started && frame.cursor == 0 {
                    stack.pop();
                    continue;
                }
                let id = frame.id.clone();
                let cursor = frame.cursor;
                let root = root.clone();
                let permit = permit.clone();
                let page = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    root.scan(&id, cursor, 128)
                })
                .await
                .map_err(|_| Status::internal("scan failed"))?
                .map_err(file_error)?;
                frame.cursor = page.next_cursor;
                frame.started = true;
                for entry in page.entries {
                    if entry.is_directory {
                        frame.children.push(entry.id.rsplit('/').next().unwrap_or_default().to_owned());
                    }
                    yield entry;
                }
            }
        };
        Ok(Response::new(Box::pin(stream)))
    }

    type ReadFileStream = Pin<
        Box<dyn tokio_stream::Stream<Item = Result<ReadFileResponse, Status>> + Send + 'static>,
    >;

    type ReadMp3Stream = Self::ReadFileStream;

    async fn read_mp3(
        &self,
        request: Request<ReadMp3Request>,
    ) -> Result<Response<Self::ReadMp3Stream>, Status> {
        let request = request.into_inner();
        let (root, namespace) = self.select_root(request.root)?;
        let converter = self
            .transcode
            .clone()
            .ok_or_else(|| Status::unavailable("compatibility conversion is not configured"))?;
        if request.id.len() > 4096 {
            return Err(Status::invalid_argument("invalid identifier"));
        }
        let format = ConvertedFormat::try_from(request.format)
            .map_err(|_| Status::invalid_argument("invalid format"))?;
        let mut http = request
            .http
            .ok_or_else(|| Status::invalid_argument("HTTP options required"))?;
        http.range = files::compact_http_range(http.range);
        let permit = self
            .reads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("media service is busy"))?;
        let stream = async_stream::try_stream! {
            let _permit = permit;
            let output = converter.get(&root, namespace, &request.id, format).await?;
            let size = output.size;
            let (http_status, offset, length) = files::http_range(size, http.range.as_deref());
            yield ReadFileResponse { part: Some(Part::Header(FileHeader {
                size_bytes: size, offset, length, content_type: transcode::content_type(format).into(), http_status,
            })) };
            let mut remaining = if http.head_only || http_status == 416 { 0 } else { length };
            let mut position = offset;
            while remaining > 0 {
                let count = remaining.min(64 * 1024) as usize;
                let data = converter.read_at(output.clone(), position, count).await?;
                if data.is_empty() { Err(Status::data_loss("conversion output changed"))?; }
                remaining -= data.len() as u64;
                position += data.len() as u64;
                yield ReadFileResponse { part: Some(Part::Data(data)) };
            }
            drop(output);
        };
        Ok(Response::new(Box::pin(stream)))
    }

    async fn read_file(
        &self,
        request: Request<ReadFileRequest>,
    ) -> Result<Response<Self::ReadFileStream>, Status> {
        let request = request.into_inner();
        let (root, _) = self.select_root(request.root)?;
        let permit = self
            .reads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("media service is busy"))?;
        if request.http.is_some() && (request.offset != 0 || request.length.is_some()) {
            return Err(Status::invalid_argument(
                "HTTP ranges cannot be combined with offset or length",
            ));
        }
        let head_only = request.http.as_ref().is_some_and(|http| http.head_only);
        let (file, content_type, size, offset, length, http_status, permit) =
            tokio::task::spawn_blocking(move || {
                let (file, content_type) = root.file(&request.id)?;
                let size = file.metadata()?.len();
                let (http_status, offset, length) = match request.http {
                    Some(http) => files::http_range(size, http.range.as_deref()),
                    None => (
                        0,
                        request.offset,
                        files::range(size, request.offset, request.length)?,
                    ),
                };
                Ok::<_, std::io::Error>((
                    file,
                    content_type,
                    size,
                    offset,
                    length,
                    http_status,
                    permit,
                ))
            })
            .await
            .map_err(|_| Status::internal("file open failed"))?
            .map_err(file_error)?;
        let stream = async_stream::try_stream! {
            let _permit = permit;
            let mut file = tokio::fs::File::from_std(file);
            file.seek(std::io::SeekFrom::Start(offset)).await.map_err(file_error)?;
            yield ReadFileResponse { part: Some(Part::Header(FileHeader { size_bytes: size, offset, length, content_type: content_type.to_owned(), http_status })) };
            let mut remaining = if head_only || http_status == 416 { 0 } else { length };
            let mut buffer = vec![0u8; 64 * 1024];
            while remaining > 0 {
                let size = remaining.min(buffer.len() as u64) as usize;
                let read = file.read(&mut buffer[..size]).await.map_err(file_error)?;
                if read == 0 { Err(Status::data_loss("file changed during read"))?; }
                remaining -= read as u64;
                yield ReadFileResponse { part: Some(Part::Data(buffer[..read].to_vec())) };
            }
        };
        Ok(Response::new(Box::pin(stream)))
    }
}

fn listen_address() -> Result<SocketAddr, Box<dyn std::error::Error>> {
    Ok(std::env::var("MEDIA_GRPC_LISTEN")
        .unwrap_or_else(|_| "0.0.0.0:50051".into())
        .parse()?)
}

fn acquired_root(path: Option<std::ffi::OsString>) -> Result<Option<files::Root>, &'static str> {
    path.map(|path| {
        files::Root::new(std::path::Path::new(&path))
            .map_err(|_| "MEDIA_ACQUIRED_DIR is not an accessible directory")
    })
    .transpose()
}

async fn healthcheck() -> Result<(), Box<dyn std::error::Error>> {
    let mut address = listen_address()?;
    if address.ip().is_unspecified() {
        address.set_ip(if address.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let mut client = MediaClient::connect(format!("http://{address}")).await?;
    let response = client.health(HealthRequest {}).await?.into_inner();
    if !response.ready {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "media service is not ready",
        )
        .into());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck().await;
    }
    let root = std::env::var_os("MUSIC_DIR").unwrap_or_else(|| "/music".into());
    let root = files::Root::new(std::path::Path::new(&root))
        .map_err(|_| "MUSIC_DIR is not an accessible directory")?;
    let mut service = Service::new(root, 16, 128);
    service.acquired = acquired_root(std::env::var_os("MEDIA_ACQUIRED_DIR"))?;
    service.transcode = transcode::Converter::from_env()?.map(Arc::new);
    let listener = tokio::net::TcpListener::bind(listen_address()?).await?;
    println!("mint-media listening on {}", listener.local_addr()?);
    let incoming = async_stream::stream! {
        loop {
            match listener.accept().await {
                Ok((socket, _)) => yield Ok::<_, std::io::Error>(socket),
                Err(error) => {
                    yield Err(error);
                    break;
                }
            }
        }
    };
    Server::builder()
        .add_service(MediaServer::new(service.clone()))
        .add_service(AnalysisMediaServer::new(service))
        .serve_with_incoming(incoming)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashSet,
        fs,
        os::unix::fs::symlink,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio_stream::StreamExt;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::current_dir().unwrap().join(format!(
                "test-library-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn legacy_requests_default_to_indexed_root_and_optional_root_config_is_checked() {
        use prost::Message;
        let legacy = &b"\x0a\x01x"[..];
        assert_eq!(ReadFileRequest::decode(legacy).unwrap().root, 0);
        assert_eq!(ReadMp3Request::decode(legacy).unwrap().root, 0);
        assert_eq!(ReadArtworkRequest::decode(legacy).unwrap().root, 0);
        let dir = TestDirectory::new();
        assert!(acquired_root(None).unwrap().is_none());
        assert!(acquired_root(Some(dir.0.join("missing").into_os_string())).is_err());
        symlink(&dir.0, dir.0.join("link")).unwrap();
        assert!(acquired_root(Some(dir.0.join("link").into_os_string())).is_err());
        assert!(acquired_root(Some(dir.0.clone().into_os_string()))
            .unwrap()
            .is_some());
    }

    fn test_picture(image: &[u8]) -> Vec<u8> {
        let original = include_bytes!("../tests/fixtures/fixture.mp3");
        let skip = if original.starts_with(b"ID3") {
            10 + original[6..10]
                .iter()
                .fold(0usize, |n, b| (n << 7) | usize::from(*b))
        } else {
            0
        };
        let mut frame = b"\0image/png\0\x03\0".to_vec();
        frame.extend_from_slice(image);
        let mut tag = b"APIC".to_vec();
        tag.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        tag.extend_from_slice(&[0, 0]);
        tag.extend_from_slice(&frame);
        let len = tag.len();
        let mut bytes = b"ID3\x03\0\0".to_vec();
        bytes.extend_from_slice(&[
            ((len >> 21) & 127) as u8,
            ((len >> 14) & 127) as u8,
            ((len >> 7) & 127) as u8,
            (len & 127) as u8,
        ]);
        bytes.extend_from_slice(&tag);
        bytes.extend_from_slice(&original[skip..]);
        bytes
    }

    fn rooted_file(id: &str, root: i32) -> Request<ReadFileRequest> {
        Request::new(ReadFileRequest {
            id: id.into(),
            offset: 0,
            length: None,
            http: None,
            root,
        })
    }

    #[tokio::test]
    async fn selected_roots_confine_reads_artwork_and_scan() {
        let dir = TestDirectory::new();
        let indexed = dir.0.join("indexed");
        let acquired = dir.0.join("acquired");
        fs::create_dir(&indexed).unwrap();
        fs::create_dir(&acquired).unwrap();
        fs::write(indexed.join("track.mp3"), b"indexed").unwrap();
        fs::write(acquired.join("track.mp3"), b"acquired").unwrap();
        fs::write(acquired.join("only.mp3"), b"audio").unwrap();
        let original_art = b"\x89PNG\r\n\x1a\noriginal";
        let acquired_art = b"\x89PNG\r\n\x1a\nacquired";
        fs::write(indexed.join("cover.mp3"), test_picture(original_art)).unwrap();
        fs::write(acquired.join("cover.mp3"), test_picture(acquired_art)).unwrap();
        symlink("../acquired/track.mp3", indexed.join("escape.mp3")).unwrap();
        symlink("../indexed/track.mp3", acquired.join("escape.mp3")).unwrap();
        symlink("../acquired", indexed.join("escape-dir")).unwrap();
        symlink("../indexed", acquired.join("escape-dir")).unwrap();
        let mut service = Service::new(files::Root::new(&indexed).unwrap(), 1, 16);
        let acquired_selector = MediaRoot::Acquired as i32;
        assert_eq!(
            service
                .read_file(rooted_file("track.mp3", acquired_selector))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::FailedPrecondition
        );
        assert_eq!(
            service
                .read_artwork(Request::new(ReadArtworkRequest {
                    id: "cover.mp3".into(),
                    root: acquired_selector
                }))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::FailedPrecondition
        );
        let mut request = mp3_request("track.mp3", None, false).into_inner();
        request.root = acquired_selector;
        assert_eq!(
            service
                .read_mp3(Request::new(request))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::FailedPrecondition
        );
        service.acquired = Some(files::Root::new(&acquired).unwrap());
        let mut limited = Service::new(files::Root::new(&indexed).unwrap(), 1, 1);
        limited.acquired = Some(files::Root::new(&acquired).unwrap());
        let held = limited
            .read_file(rooted_file("track.mp3", acquired_selector))
            .await
            .unwrap();
        assert_eq!(
            limited
                .read_file(rooted_file("track.mp3", 0))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::ResourceExhausted
        );
        drop(held);
        let art_permits = limited.artwork.clone().try_acquire_many_owned(4).unwrap();
        assert_eq!(
            limited
                .read_artwork(Request::new(ReadArtworkRequest {
                    id: "cover.mp3".into(),
                    root: acquired_selector,
                }))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::ResourceExhausted
        );
        drop(art_permits);
        for (root, expected, image) in [
            (0, b"indexed".as_slice(), original_art.as_slice()),
            (
                acquired_selector,
                b"acquired".as_slice(),
                acquired_art.as_slice(),
            ),
        ] {
            let mut stream = service
                .read_file(rooted_file("track.mp3", root))
                .await
                .unwrap()
                .into_inner();
            assert!(matches!(
                stream.next().await.unwrap().unwrap().part,
                Some(Part::Header(_))
            ));
            assert!(
                matches!(stream.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == expected)
            );
            let art = service
                .read_artwork(Request::new(ReadArtworkRequest {
                    id: "cover.mp3".into(),
                    root,
                }))
                .await
                .unwrap()
                .into_inner();
            assert_eq!(art.data, image);
            assert_eq!(art.content_type, "image/png");
            for id in [
                "../track.mp3",
                "/track.mp3",
                "escape.mp3",
                "escape-dir/track.mp3",
            ] {
                assert!(
                    service.read_file(rooted_file(id, root)).await.is_err(),
                    "{root} {id}"
                );
                assert!(
                    service
                        .read_artwork(Request::new(ReadArtworkRequest {
                            id: id.into(),
                            root
                        }))
                        .await
                        .is_err(),
                    "{root} {id}"
                );
            }
        }
        assert_eq!(
            service
                .read_file(rooted_file("only.mp3", 0))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::NotFound
        );
        assert_eq!(
            service
                .read_file(rooted_file("missing.mp3", acquired_selector))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::NotFound
        );
        let mut scan = service
            .scan_library(Request::new(ScanLibraryRequest {}))
            .await
            .unwrap()
            .into_inner();
        let mut ids = Vec::new();
        while let Some(entry) = scan.next().await {
            ids.push(entry.unwrap().id);
        }
        assert!(ids.contains(&"track.mp3".to_owned()));
        assert!(!ids.contains(&"only.mp3".to_owned()));
        for root in [-1, 2, i32::MAX] {
            assert_eq!(
                service
                    .read_file(rooted_file("track.mp3", root))
                    .await
                    .err()
                    .unwrap()
                    .code(),
                tonic::Code::InvalidArgument
            );
            assert_eq!(
                service
                    .read_artwork(Request::new(ReadArtworkRequest {
                        id: "track.mp3".into(),
                        root
                    }))
                    .await
                    .err()
                    .unwrap()
                    .code(),
                tonic::Code::InvalidArgument
            );
            let mut request = mp3_request("track.mp3", None, false).into_inner();
            request.root = root;
            assert_eq!(
                service
                    .read_mp3(Request::new(request))
                    .await
                    .err()
                    .unwrap()
                    .code(),
                tonic::Code::InvalidArgument
            );
        }
    }

    #[tokio::test]
    async fn library_stream_recurses_and_pages_without_following_symlinks() {
        let directory = TestDirectory::new();
        let root = directory.0.join("root");
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        fs::create_dir(root.join("nested/deep")).unwrap();
        fs::write(root.join("nested/deep/last.mp3"), b"audio").unwrap();
        fs::create_dir(directory.0.join("outside")).unwrap();
        fs::write(directory.0.join("outside/secret.mp3"), b"secret").unwrap();
        symlink("../outside", root.join("escape")).unwrap();
        symlink("../../outside/secret.mp3", root.join("nested/link.mp3")).unwrap();
        for n in 0..150 {
            fs::write(root.join(format!("root-{n:03}.mp3")), b"audio").unwrap();
            fs::write(root.join(format!("nested/child-{n:03}.flac")), b"audio").unwrap();
        }
        let service = Service::new(files::Root::new(&root).unwrap(), 1, 1);
        let mut stream = service
            .scan_library(Request::new(ScanLibraryRequest {}))
            .await
            .unwrap()
            .into_inner();
        let mut ids = HashSet::new();
        while let Some(entry) = stream.next().await {
            let entry = entry.unwrap();
            assert!(ids.insert(entry.id), "duplicate library entry");
        }
        assert_eq!(ids.len(), 303);
        assert!(ids.contains("nested"));
        assert!(ids.contains("nested/deep"));
        assert!(ids.contains("nested/deep/last.mp3"));
        for n in 0..150 {
            assert!(ids.contains(&format!("root-{n:03}.mp3")));
            assert!(ids.contains(&format!("nested/child-{n:03}.flac")));
        }
        assert!(!ids.contains("escape"));
        assert!(!ids.contains("nested/link.mp3"));
    }

    #[tokio::test]
    async fn library_stream_reports_errors_and_releases_permit_on_drop() {
        let directory = TestDirectory::new();
        fs::create_dir(directory.0.join("vanish")).unwrap();
        let service = Service::new(files::Root::new(&directory.0).unwrap(), 1, 1);
        let mut stream = service
            .scan_library(Request::new(ScanLibraryRequest {}))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            service
                .scan_library(Request::new(ScanLibraryRequest {}))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::ResourceExhausted
        );
        assert_eq!(stream.next().await.unwrap().unwrap().id, "vanish");
        fs::remove_dir(directory.0.join("vanish")).unwrap();
        assert_eq!(
            stream.next().await.unwrap().unwrap_err().code(),
            tonic::Code::NotFound
        );
        drop(stream);
        assert_eq!(service.scans.available_permits(), 1);
        let stream = service
            .scan_library(Request::new(ScanLibraryRequest {}))
            .await
            .unwrap()
            .into_inner();
        drop(stream);
        assert_eq!(service.scans.available_permits(), 1);
    }

    #[tokio::test]
    async fn scans_and_playback_have_independent_concurrency_limits() {
        let directory = TestDirectory::new();
        fs::write(directory.0.join("track.mp3"), b"audio").unwrap();
        let service = Service::new(files::Root::new(&directory.0).unwrap(), 1, 1);
        let scan = service
            .scan_library(Request::new(ScanLibraryRequest {}))
            .await
            .unwrap()
            .into_inner();
        let request = || {
            Request::new(ReadFileRequest {
                id: "track.mp3".into(),
                offset: 0,
                length: None,
                http: None,
                root: 0,
            })
        };
        let read = service.read_file(request()).await.unwrap().into_inner();
        assert_eq!(
            service
                .scan_library(Request::new(ScanLibraryRequest {}))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::ResourceExhausted
        );
        assert_eq!(
            service.read_file(request()).await.err().unwrap().code(),
            tonic::Code::ResourceExhausted
        );
        drop(scan);
        drop(read);
        assert_eq!(service.scans.available_permits(), 1);
        assert_eq!(service.reads.available_permits(), 1);
    }

    #[tokio::test]
    async fn streams_exact_ranges_and_rejects_unsatisfiable_requests() {
        let directory = std::env::current_dir().unwrap().join(format!(
            "test-stream-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("track.mp3"), b"0123456789").unwrap();
        let service = Service::new(files::Root::new(&directory).unwrap(), 1, 1);
        let request = ReadFileRequest {
            id: "track.mp3".into(),
            offset: 2,
            length: Some(4),
            http: None,
            root: 0,
        };
        let mut stream = service
            .read_file(Request::new(request))
            .await
            .unwrap()
            .into_inner();
        match stream.next().await.unwrap().unwrap().part.unwrap() {
            Part::Header(header) => {
                assert_eq!(
                    (header.size_bytes, header.offset, header.length),
                    (10, 2, 4)
                );
                assert_eq!(header.http_status, 0);
            }
            _ => panic!("missing header"),
        }
        assert!(
            matches!(stream.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == b"2345")
        );
        assert!(stream.next().await.is_none());
        drop(stream);

        let request = ReadFileRequest {
            id: "track.mp3".into(),
            offset: 10,
            length: Some(1),
            http: None,
            root: 0,
        };
        assert_eq!(
            service
                .read_file(Request::new(request))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::InvalidArgument
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn http_range_and_head_use_one_open_file() {
        let directory = TestDirectory::new();
        let path = directory.0.join("track.flac");
        fs::write(&path, b"0123456789").unwrap();
        let service = Service::new(files::Root::new(&directory.0).unwrap(), 1, 1);
        let http_request = |range: Option<&str>, head_only| ReadFileRequest {
            id: "track.flac".into(),
            offset: 0,
            length: None,
            http: Some(proto::HttpReadOptions {
                range: range.map(str::to_owned),
                head_only,
            }),
            root: 0,
        };

        let mut stream = service
            .read_file(Request::new(http_request(Some("bytes=-4"), false)))
            .await
            .unwrap()
            .into_inner();
        fs::rename(&path, directory.0.join("opened.flac")).unwrap();
        fs::write(&path, b"replacement").unwrap();
        let Part::Header(header) = stream.next().await.unwrap().unwrap().part.unwrap() else {
            panic!("missing header");
        };
        assert_eq!(
            (
                header.http_status,
                header.size_bytes,
                header.offset,
                header.length
            ),
            (206, 10, 6, 4)
        );
        assert_eq!(header.content_type, "audio/flac");
        assert!(
            matches!(stream.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == b"6789")
        );
        assert!(stream.next().await.is_none());
        drop(stream);

        let mut head = service
            .read_file(Request::new(http_request(Some("bytes=2-4"), true)))
            .await
            .unwrap()
            .into_inner();
        let Part::Header(header) = head.next().await.unwrap().unwrap().part.unwrap() else {
            panic!("missing header");
        };
        assert_eq!(
            (
                header.http_status,
                header.size_bytes,
                header.offset,
                header.length
            ),
            (206, 11, 2, 3)
        );
        assert!(head.next().await.is_none());
        drop(head);

        let mut invalid = service
            .read_file(Request::new(http_request(Some("bytes=99-"), false)))
            .await
            .unwrap()
            .into_inner();
        let Part::Header(header) = invalid.next().await.unwrap().unwrap().part.unwrap() else {
            panic!("missing header");
        };
        assert_eq!(
            (
                header.http_status,
                header.size_bytes,
                header.offset,
                header.length
            ),
            (416, 11, 0, 0)
        );
        assert!(invalid.next().await.is_none());
        drop(invalid);

        let mut mixed = http_request(None, false);
        mixed.length = Some(1);
        assert_eq!(
            service
                .read_file(Request::new(mixed))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::InvalidArgument
        );
    }

    #[tokio::test]
    async fn a_file_truncated_after_its_header_fails_the_stream() {
        let directory = TestDirectory::new();
        let path = directory.0.join("track.mp3");
        fs::write(&path, b"0123456789").unwrap();
        let service = Service::new(files::Root::new(&directory.0).unwrap(), 1, 1);
        let mut stream = service
            .read_file(Request::new(ReadFileRequest {
                id: "track.mp3".into(),
                offset: 0,
                length: None,
                http: Some(proto::HttpReadOptions {
                    range: None,
                    head_only: false,
                }),
                root: 0,
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(matches!(
            stream.next().await.unwrap().unwrap().part,
            Some(Part::Header(_))
        ));
        fs::write(path, b"0").unwrap();
        assert!(
            matches!(stream.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == b"0")
        );
        assert_eq!(
            stream.next().await.unwrap().unwrap_err().code(),
            tonic::Code::DataLoss
        );
    }

    fn mp3_request(id: &str, range: Option<&str>, head_only: bool) -> Request<ReadMp3Request> {
        Request::new(ReadMp3Request {
            id: id.into(),
            http: Some(proto::HttpReadOptions {
                range: range.map(str::to_owned),
                head_only,
            }),
            root: 0,
            format: 0,
        })
    }

    fn rooted_mp3(id: &str, root: MediaRoot, head_only: bool) -> Request<ReadMp3Request> {
        let mut request = mp3_request(id, None, head_only).into_inner();
        request.root = root as i32;
        Request::new(request)
    }

    async fn mp3_bytes(service: &Service, id: &str, root: MediaRoot) -> Vec<u8> {
        let mut stream = service
            .read_mp3(rooted_mp3(id, root, false))
            .await
            .unwrap()
            .into_inner();
        assert!(matches!(
            stream.next().await.unwrap().unwrap().part,
            Some(Part::Header(_))
        ));
        let mut output = Vec::new();
        while let Some(part) = stream.next().await {
            let Part::Data(data) = part.unwrap().part.unwrap() else {
                panic!("data")
            };
            output.extend(data);
        }
        output
    }

    #[tokio::test]
    async fn acquired_mp3_real_conversion_and_cache_namespaces() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let Some(ffmpeg) = std::env::var_os("MINT_MEDIA_TEST_FFMPEG") else {
            eprintln!("MINT_MEDIA_TEST_FFMPEG not set; skipping real conversion");
            return;
        };
        let dir = TestDirectory::new();
        let indexed = dir.0.join("indexed");
        let acquired = dir.0.join("acquired");
        let cache = dir.0.join("cache");
        for path in [&indexed, &acquired, &cache] {
            fs::create_dir(path).unwrap();
        }
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::copy("tests/fixtures/fixture.flac", indexed.join("track.flac")).unwrap();
        fs::copy("tests/fixtures/fixture.flac", indexed.join("shared.flac")).unwrap();
        fs::hard_link(indexed.join("shared.flac"), acquired.join("shared.flac")).unwrap();
        assert_eq!(
            fs::metadata(indexed.join("shared.flac")).unwrap().ino(),
            fs::metadata(acquired.join("shared.flac")).unwrap().ino()
        );
        assert!(std::process::Command::new(&ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=523:duration=1",
                "-y"
            ])
            .arg(acquired.join("track.flac"))
            .status()
            .unwrap()
            .success());
        symlink("../indexed/track.flac", acquired.join("escape.flac")).unwrap();
        symlink("../acquired/track.flac", indexed.join("escape.flac")).unwrap();
        let converter =
            Arc::new(transcode::Converter::new(&cache, PathBuf::from(ffmpeg).as_path()).unwrap());
        let mut service = Service::new(files::Root::new(&indexed).unwrap(), 1, 16);
        service.acquired = Some(files::Root::new(&acquired).unwrap());
        service.transcode = Some(converter.clone());
        let original = mp3_bytes(&service, "track.flac", MediaRoot::Indexed).await;
        let upgrade = mp3_bytes(&service, "track.flac", MediaRoot::Acquired).await;
        assert!(!original.is_empty() && !upgrade.is_empty());
        assert_ne!(original, upgrade);
        assert_eq!(
            mp3_bytes(&service, "track.flac", MediaRoot::Indexed).await,
            original
        );
        assert_eq!(
            mp3_bytes(&service, "track.flac", MediaRoot::Acquired).await,
            upgrade
        );
        assert_eq!(converter.cache_stats().0, 2);
        let mut first = service
            .read_mp3(rooted_mp3("shared.flac", MediaRoot::Indexed, false))
            .await
            .unwrap()
            .into_inner();
        assert!(first.next().await.unwrap().is_ok());
        let mut second = service
            .read_mp3(rooted_mp3("shared.flac", MediaRoot::Acquired, true))
            .await
            .unwrap()
            .into_inner();
        assert!(second.next().await.unwrap().is_ok());
        assert_eq!(converter.cache_stats().0, 4);
        assert!(second.next().await.is_none());
        drop(first);
        for root in [MediaRoot::Indexed, MediaRoot::Acquired] {
            for id in ["../track.flac", "/track.flac", "escape.flac"] {
                let mut stream = service
                    .read_mp3(rooted_mp3(id, root, false))
                    .await
                    .unwrap()
                    .into_inner();
                assert!(stream.next().await.unwrap().is_err(), "{root:?} {id}");
            }
        }
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn small_copies_are_smaller_separate_and_always_the_same_bytes() {
        use std::os::unix::fs::PermissionsExt;
        let Some(ffmpeg) = std::env::var_os("MINT_MEDIA_TEST_FFMPEG") else {
            eprintln!("MINT_MEDIA_TEST_FFMPEG not set; skipping real conversion");
            return;
        };
        let dir = TestDirectory::new();
        let (music, cache) = (dir.0.join("music"), dir.0.join("cache"));
        fs::create_dir(&music).unwrap();
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(std::process::Command::new(&ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "anoisesrc=d=5:c=pink"])
            .arg(music.join("track.flac"))
            .status()
            .unwrap()
            .success());
        // Nothing is kept, so every read converts again.
        let converter = Arc::new(
            transcode::Converter::new(&cache, PathBuf::from(ffmpeg).as_path())
                .unwrap()
                .with_limits(1 << 20, 1),
        );
        let mut service = Service::new(files::Root::new(&music).unwrap(), 1, 8);
        service.transcode = Some(converter);
        let read = |format: i32| {
            let service = &service;
            async move {
                let mut request = mp3_request("track.flac", None, false).into_inner();
                request.format = format;
                let mut stream = service.read_mp3(Request::new(request)).await?.into_inner();
                let (mut kind, mut bytes) = (String::new(), Vec::new());
                while let Some(part) = stream.next().await {
                    match part?.part.unwrap() {
                        Part::Header(header) => kind = header.content_type,
                        Part::Data(data) => bytes.extend(data),
                    }
                }
                Ok::<_, Status>((kind, bytes))
            }
        };
        let (kind, full) = read(ConvertedFormat::Mp3 as i32).await.unwrap();
        assert_eq!(kind, "audio/mpeg");
        let (kind, small) = read(ConvertedFormat::Mp3Small as i32).await.unwrap();
        assert_eq!(kind, "audio/mpeg");
        assert!(small.len() * 3 < full.len() * 2);
        let (kind, opus) = read(ConvertedFormat::OpusSmall as i32).await.unwrap();
        assert_eq!((kind.as_str(), &opus[..4]), ("audio/ogg", &b"OggS"[..]));
        assert!(opus.len() * 2 < full.len());
        read(ConvertedFormat::Mp3 as i32).await.unwrap();
        assert_eq!(
            read(ConvertedFormat::OpusSmall as i32).await.unwrap().1,
            opus
        );
        assert_eq!(
            read(9).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
    }

    #[tokio::test]
    async fn acquired_mp3_coalesces_only_within_each_root_and_counts_pins() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let indexed = dir.0.join("indexed");
        let acquired = dir.0.join("acquired");
        let cache = dir.0.join("cache");
        for path in [&indexed, &acquired, &cache] {
            fs::create_dir(path).unwrap();
        }
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(indexed.join("track.flac"), b"audio").unwrap();
        fs::hard_link(indexed.join("track.flac"), acquired.join("track.flac")).unwrap();
        let count = dir.0.join("count");
        let script = dir.0.join("converter");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho x >> '{}'\n/bin/sleep 0.2\nprintf 0123456789\n",
                count.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let converter = Arc::new(transcode::Converter::new(&cache, &script).unwrap());
        let mut service = Service::new(files::Root::new(&indexed).unwrap(), 1, 16);
        service.acquired = Some(files::Root::new(&acquired).unwrap());
        service.transcode = Some(converter.clone());
        let mut a = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Indexed, false))
            .await
            .unwrap()
            .into_inner();
        let mut b = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Acquired, false))
            .await
            .unwrap()
            .into_inner();
        let mut a2 = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Indexed, false))
            .await
            .unwrap()
            .into_inner();
        let mut b2 = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Acquired, false))
            .await
            .unwrap()
            .into_inner();
        let (a_header, b_header, a2_header, b2_header) =
            tokio::join!(a.next(), b.next(), a2.next(), b2.next());
        for header in [a_header, b_header, a2_header, b2_header] {
            assert!(header.unwrap().is_ok());
        }
        assert_eq!(fs::read_to_string(count).unwrap().lines().count(), 2);
        assert_eq!(converter.cache_stats(), (2, 20));
        drop((a, b, a2, b2));

        let converter = Arc::new(
            transcode::Converter::new(&cache, &script)
                .unwrap()
                .with_limits(10, 1),
        );
        service.transcode = Some(converter.clone());
        let mut pinned = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Indexed, false))
            .await
            .unwrap()
            .into_inner();
        assert!(pinned.next().await.unwrap().is_ok());
        let mut other = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Acquired, false))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            other.next().await.unwrap().unwrap_err().code(),
            tonic::Code::ResourceExhausted
        );
        assert_eq!(converter.cache_stats(), (1, 10));
        drop(pinned);
        let mut other = service
            .read_mp3(rooted_mp3("track.flac", MediaRoot::Acquired, false))
            .await
            .unwrap()
            .into_inner();
        assert!(other.next().await.unwrap().is_ok());
        assert_eq!(converter.cache_stats(), (1, 10));
    }

    #[test]
    fn mp3_requires_private_cache_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(transcode::Converter::new(&cache, std::path::Path::new("/bin/true")).is_err());
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&cache, dir.0.join("link")).unwrap();
        assert!(
            transcode::Converter::new(&dir.0.join("link"), std::path::Path::new("/bin/true"))
                .is_err()
        );
        assert!(transcode::Converter::new(&cache, std::path::Path::new("ffmpeg")).is_err());
        assert!(transcode::Converter::new(&cache, std::path::Path::new("/bin/true")).is_ok());
    }

    #[tokio::test]
    async fn mp3_conversion_ranges_head_and_errors() {
        use std::os::unix::fs::PermissionsExt;
        let Some(ffmpeg) = std::env::var_os("MINT_MEDIA_TEST_FFMPEG") else {
            eprintln!("MINT_MEDIA_TEST_FFMPEG not set; skipping real conversion");
            return;
        };
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        let root = dir.0.join("root");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(&root).unwrap();
        fs::copy("tests/fixtures/fixture.flac", root.join("track.flac")).unwrap();
        fs::copy("tests/fixtures/fixture.wav", root.join("secret.wav")).unwrap();
        fs::write(
            root.join("playlist.flac"),
            format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:0.5,\n{}\n#EXT-X-ENDLIST\n", root.join("secret.wav").display()),
        ).unwrap();
        fs::write(root.join("bad.flac"), b"not audio").unwrap();
        symlink("track.flac", root.join("link.flac")).unwrap();
        let count = dir.0.join("count");
        let wrapper = dir.0.join("ffmpeg");
        let executable = PathBuf::from(ffmpeg);
        let quoted = executable.to_str().unwrap().replace('\'', "'\\''");
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\necho x >> '{}'\nexec '{}' \"$@\"\n",
                count.display(),
                quoted
            ),
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        let mut service = Service::new(files::Root::new(&root).unwrap(), 1, 8);
        assert_eq!(
            service
                .read_mp3(mp3_request("track.flac", None, false))
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::Unavailable
        );
        service.transcode = Some(Arc::new(
            transcode::Converter::new(&cache, &wrapper).unwrap(),
        ));
        let mut full = service
            .read_mp3(mp3_request("track.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        let Part::Header(header) = full.next().await.unwrap().unwrap().part.unwrap() else {
            panic!("header")
        };
        assert_eq!(
            (
                header.http_status,
                header.offset,
                header.content_type.as_str()
            ),
            (200, 0, "audio/mpeg")
        );
        let mut bytes = Vec::new();
        while let Some(part) = full.next().await {
            let Part::Data(data) = part.unwrap().part.unwrap() else {
                panic!("data")
            };
            bytes.extend(data);
        }
        assert_eq!(bytes.len() as u64, header.size_bytes);
        assert!(bytes.len() > 100);
        drop(full);
        let mut ranged = service
            .read_mp3(mp3_request("track.flac", Some("bytes=7-30"), false))
            .await
            .unwrap()
            .into_inner();
        let Part::Header(h) = ranged.next().await.unwrap().unwrap().part.unwrap() else {
            panic!("header")
        };
        assert_eq!(
            (h.http_status, h.size_bytes, h.offset, h.length),
            (206, header.size_bytes, 7, 24)
        );
        assert!(
            matches!(ranged.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == bytes[7..31])
        );
        assert!(ranged.next().await.is_none());
        drop(ranged);
        for (range, head, status) in [
            (Some("bytes=-12"), true, 206),
            (Some("bytes=999999-"), false, 416),
        ] {
            let mut stream = service
                .read_mp3(mp3_request("track.flac", range, head))
                .await
                .unwrap()
                .into_inner();
            let Part::Header(h) = stream.next().await.unwrap().unwrap().part.unwrap() else {
                panic!("header")
            };
            assert_eq!(h.http_status, status);
            assert!(stream.next().await.is_none());
        }
        let mut a = service
            .read_mp3(mp3_request("track.flac", Some("bytes=10-40"), false))
            .await
            .unwrap()
            .into_inner();
        let mut b = service
            .read_mp3(mp3_request("track.flac", Some("bytes=50-80"), false))
            .await
            .unwrap()
            .into_inner();
        assert!(matches!(
            a.next().await.unwrap().unwrap().part,
            Some(Part::Header(_))
        ));
        assert!(matches!(
            b.next().await.unwrap().unwrap().part,
            Some(Part::Header(_))
        ));
        assert!(
            matches!(a.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == bytes[10..41])
        );
        assert!(
            matches!(b.next().await.unwrap().unwrap().part, Some(Part::Data(data)) if data == bytes[50..81])
        );
        assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
        drop(a);
        drop(b);
        for id in ["bad.flac", "../track.flac", "link.flac", "playlist.flac"] {
            let mut stream = service
                .read_mp3(mp3_request(id, None, false))
                .await
                .unwrap()
                .into_inner();
            assert!(stream.next().await.unwrap().is_err(), "{id}");
        }
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn mp3_busy_and_cancel_kills_child() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        for id in ["track.flac", "other.flac", "third.flac"] {
            fs::write(dir.0.join(id), b"audio\n").unwrap();
        }
        fs::write(dir.0.join("cached.flac"), b"ready\n").unwrap();
        let script = dir.0.join("converter");
        let pidfile = dir.0.join("pid");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nIFS= read -r line\nif [ \"$line\" = ready ]; then printf 0123456789; exit; fi\necho $$ > '{}'\nexec /bin/sleep 30\n",
                pidfile.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let mut service = Service::new(files::Root::new(&dir.0).unwrap(), 1, 8);
        service.transcode = Some(Arc::new(
            transcode::Converter::new(&cache, &script).unwrap(),
        ));
        let mut cached = service
            .read_mp3(mp3_request("cached.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        assert!(cached.next().await.unwrap().is_ok());
        let mut first = service
            .read_mp3(mp3_request("track.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        let task = tokio::spawn(async move { first.next().await });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !pidfile.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid: libc::pid_t = fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut second = service
            .read_mp3(mp3_request("other.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        let task2 = tokio::spawn(async move { second.next().await });
        let pid2 = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Ok(value) = fs::read_to_string(&pidfile) {
                    if let Ok(other) = value.trim().parse::<libc::pid_t>() {
                        if other != pid {
                            break other;
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let mut third = service
            .read_mp3(mp3_request("third.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            third.next().await.unwrap().unwrap_err().code(),
            tonic::Code::ResourceExhausted
        );
        let mut cache_hit = service
            .read_mp3(mp3_request("cached.flac", Some("bytes=1-3"), true))
            .await
            .unwrap()
            .into_inner();
        assert!(
            matches!(cache_hit.next().await.unwrap().unwrap().part, Some(Part::Header(h)) if h.http_status == 206)
        );
        drop(cache_hit);
        drop(cached);
        task.abort();
        task2.abort();
        let _ = task.await;
        let _ = task2.await;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while unsafe { libc::kill(pid, 0) } == 0 || unsafe { libc::kill(pid2, 0) } == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
        assert!(service
            .read_mp3(mp3_request("track.flac", None, false))
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn mp3_rejects_source_changed_during_conversion() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        let source = dir.0.join("track.flac");
        fs::write(&source, b"old").unwrap();
        let marker = dir.0.join("started");
        let script = dir.0.join("converter");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho started > '{}'\n/bin/sleep 0.3\nprintf output\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let mut service = Service::new(files::Root::new(&dir.0).unwrap(), 1, 8);
        service.transcode = Some(Arc::new(
            transcode::Converter::new(&cache, &script).unwrap(),
        ));
        let mut stream = service
            .read_mp3(mp3_request("track.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        let task = tokio::spawn(async move { stream.next().await });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !marker.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        fs::write(source, b"changed").unwrap();
        assert_eq!(
            task.await.unwrap().unwrap().unwrap_err().code(),
            tonic::Code::FailedPrecondition
        );
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn mp3_coalesces_waiters_and_invalidates_changed_sources() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        let source = dir.0.join("track.flac");
        fs::write(&source, b"source").unwrap();
        let count = dir.0.join("count");
        let script = dir.0.join("converter");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho x >> '{}'\n/bin/sleep 0.3\nprintf 0123456789\n",
                count.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let converter = Arc::new(transcode::Converter::new(&cache, &script).unwrap());
        let mut service = Service::new(files::Root::new(&dir.0).unwrap(), 1, 8);
        service.transcode = Some(converter.clone());
        let mut first = service
            .read_mp3(mp3_request("track.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        let mut second = service
            .read_mp3(mp3_request("track.flac", Some("bytes=2-4"), false))
            .await
            .unwrap()
            .into_inner();
        let task1 = tokio::spawn(async move { first.next().await });
        let task2 = tokio::spawn(async move {
            let header = second.next().await.unwrap().unwrap();
            let data = second.next().await.unwrap().unwrap();
            (header, data)
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while converter.waiters("track.flac") != 2 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        task1.abort();
        let _ = task1.await;
        let (header, data) = task2.await.unwrap();
        assert!(matches!(header.part, Some(Part::Header(h)) if h.http_status == 206));
        assert!(matches!(data.part, Some(Part::Data(data)) if data == b"234"));
        assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
        let mut head = service
            .read_mp3(mp3_request("track.flac", None, true))
            .await
            .unwrap()
            .into_inner();
        assert!(head.next().await.unwrap().is_ok());
        assert!(head.next().await.is_none());
        drop(head);
        assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
        fs::write(&source, b"changed input").unwrap();
        let mut changed = service
            .read_mp3(mp3_request("track.flac", None, true))
            .await
            .unwrap()
            .into_inner();
        assert!(changed.next().await.unwrap().is_ok());
        drop(changed);
        assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 2);
        fs::rename(&source, dir.0.join("old.flac")).unwrap();
        fs::write(&source, b"changed input").unwrap();
        let mut replaced = service
            .read_mp3(mp3_request("track.flac", None, true))
            .await
            .unwrap()
            .into_inner();
        assert!(replaced.next().await.unwrap().is_ok());
        drop(replaced);
        assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 3);
    }

    #[tokio::test]
    async fn mp3_cache_evicts_only_unpinned_entries() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        for id in ["a.flac", "b.flac", "c.flac"] {
            fs::write(dir.0.join(id), b"source").unwrap();
        }
        let script = dir.0.join("converter");
        fs::write(&script, "#!/bin/sh\nprintf 0123456789\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        for (bytes, entries) in [(20, 2), (10, 2), (100, 1)] {
            let mut service = Service::new(files::Root::new(&dir.0).unwrap(), 1, 8);
            service.transcode = Some(Arc::new(
                transcode::Converter::new(&cache, &script)
                    .unwrap()
                    .with_limits(bytes, entries),
            ));
            let mut a = service
                .read_mp3(mp3_request("a.flac", None, false))
                .await
                .unwrap()
                .into_inner();
            assert!(a.next().await.unwrap().is_ok());
            let mut b = service
                .read_mp3(mp3_request("b.flac", None, false))
                .await
                .unwrap()
                .into_inner();
            let result = b.next().await.unwrap();
            if bytes == 20 {
                assert!(result.is_ok());
                for _ in 0..5 {
                    let mut c = service
                        .read_mp3(mp3_request("c.flac", None, false))
                        .await
                        .unwrap()
                        .into_inner();
                    assert_eq!(
                        c.next().await.unwrap().unwrap_err().code(),
                        tonic::Code::ResourceExhausted
                    );
                    assert_eq!(service.transcode.as_ref().unwrap().cache_stats(), (2, 20));
                }
                drop(a);
                let mut c = service
                    .read_mp3(mp3_request("c.flac", None, false))
                    .await
                    .unwrap()
                    .into_inner();
                assert!(c.next().await.unwrap().is_ok());
                assert_eq!(service.transcode.as_ref().unwrap().cache_stats(), (2, 20));
            } else {
                assert_eq!(result.unwrap_err().code(), tonic::Code::ResourceExhausted);
                drop(a);
                drop(b);
                let mut b = service
                    .read_mp3(mp3_request("b.flac", None, false))
                    .await
                    .unwrap()
                    .into_inner();
                assert!(b.next().await.unwrap().is_ok());
            }
        }
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn stalled_publication_does_not_block_cancel_or_cached_reads() {
        use std::{
            os::unix::fs::PermissionsExt,
            sync::{mpsc, Mutex},
        };
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        for id in ["cached.flac", "stall.flac"] {
            fs::write(dir.0.join(id), b"audio").unwrap();
        }
        let script = dir.0.join("converter");
        fs::write(&script, "#!/bin/sh\nprintf '%010d' $$\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        struct Release(mpsc::Sender<()>);
        impl Drop for Release {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let release = Release(release_tx);
        let hook = Arc::new(transcode::PublishHook {
            id: "stall.flac".into(),
            entered: entered_tx,
            release: Mutex::new(Some(release_rx)),
        });
        let converter = Arc::new(
            transcode::Converter::new(&cache, &script)
                .unwrap()
                .with_publish_hook(hook),
        );
        let mut service = Service::new(files::Root::new(&dir.0).unwrap(), 1, 8);
        service.transcode = Some(converter.clone());
        let mut cached = service
            .read_mp3(mp3_request("cached.flac", None, true))
            .await
            .unwrap()
            .into_inner();
        assert!(cached.next().await.unwrap().is_ok());
        drop(cached);
        let mut stalled = service
            .read_mp3(mp3_request("stall.flac", None, false))
            .await
            .unwrap()
            .into_inner();
        let task = tokio::spawn(async move { stalled.next().await });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while entered_rx.try_recv().is_err() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        tokio::time::timeout(std::time::Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(converter.available_slots(), 1);
        let mut cached = service
            .read_mp3(mp3_request("cached.flac", None, true))
            .await
            .unwrap()
            .into_inner();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), cached.next())
                .await
                .unwrap()
                .unwrap()
                .is_ok()
        );
        assert_eq!(converter.cache_stats(), (1, 10));
        let fresh = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            mp3_bytes(&service, "stall.flac", MediaRoot::Indexed),
        )
        .await
        .unwrap();
        assert_eq!(converter.cache_stats(), (2, 20));
        release.0.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while converter.available_slots() != 2 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(converter.cache_stats(), (2, 20));
        assert_eq!(
            mp3_bytes(&service, "stall.flac", MediaRoot::Indexed).await,
            fresh
        );
    }

    #[tokio::test]
    async fn mp3_cache_shutdown_releases_unpinned_output() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.0.join("a.flac"), b"source").unwrap();
        let script = dir.0.join("converter");
        fs::write(&script, "#!/bin/sh\nprintf 0123456789\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let root = files::Root::new(&dir.0).unwrap();
        let converter = Arc::new(transcode::Converter::new(&cache, &script).unwrap());
        let output = converter
            .get(&root, MediaRoot::Indexed, "a.flac", ConvertedFormat::Mp3)
            .await
            .unwrap();
        let weak = Arc::downgrade(&output);
        assert_eq!(converter.cache_stats(), (1, 10));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while Arc::strong_count(&converter) != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        drop(converter);
        assert!(weak.upgrade().is_some());
        drop(output);
        assert!(weak.upgrade().is_none());
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn mp3_output_limit_discards_conversion() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.0.join("track.flac"), b"source").unwrap();
        let script = dir.0.join("converter");
        fs::write(&script, "#!/bin/sh\nprintf 01234567890\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let converter = Arc::new(
            transcode::Converter::new(&cache, &script)
                .unwrap()
                .with_output_limit(10),
        );
        let root = files::Root::new(&dir.0).unwrap();
        assert_eq!(
            converter
                .get(
                    &root,
                    MediaRoot::Indexed,
                    "track.flac",
                    ConvertedFormat::Mp3
                )
                .await
                .err()
                .unwrap()
                .code(),
            tonic::Code::ResourceExhausted
        );
        assert_eq!(converter.cache_stats(), (0, 0));
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn mp3_grpc_disconnect_cancels_conversion() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        let pidfile = dir.0.join("pid");
        let script = dir.0.join("converter");
        let ffmpeg = std::env::var_os("MINT_MEDIA_TEST_FFMPEG").map(PathBuf::from);
        let command = if let Some(ffmpeg) = &ffmpeg {
            let status = std::process::Command::new(ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=44100:cl=mono",
                    "-t",
                    "10",
                    "-y",
                ])
                .arg(dir.0.join("track.wav"))
                .status()
                .unwrap();
            assert!(status.success());
            format!(
                "'{}' -re \"$@\"",
                ffmpeg.to_str().unwrap().replace('\'', "'\\''")
            )
        } else {
            fs::write(dir.0.join("track.wav"), b"audio").unwrap();
            "/bin/sleep 30".into()
        };
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec {command}\n",
                pidfile.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let mut service = Service::new(files::Root::new(&dir.0).unwrap(), 1, 8);
        service.transcode = Some(Arc::new(
            transcode::Converter::new(&cache, &script).unwrap(),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = async_stream::stream! {
            loop {
                match listener.accept().await {
                    Ok((socket, _)) => yield Ok::<_, std::io::Error>(socket),
                    Err(error) => { yield Err(error); break; }
                }
            }
        };
        let server = tokio::spawn(async move {
            Server::builder()
                .add_service(MediaServer::new(service))
                .serve_with_incoming(incoming)
                .await
        });
        let mut client = MediaClient::connect(format!("http://{address}"))
            .await
            .unwrap();
        let response = client
            .read_mp3(mp3_request("track.wav", None, false))
            .await
            .unwrap();
        let mut response = response.into_inner();
        let pending = tokio::spawn(async move { response.message().await });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !pidfile.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid: libc::pid_t = fs::read_to_string(pidfile).unwrap().trim().parse().unwrap();
        if let Some(ffmpeg) = ffmpeg {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while fs::read_link(format!("/proc/{pid}/exe")).ok().as_deref()
                    != Some(ffmpeg.as_path())
                {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        pending.abort();
        let _ = pending.await;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
        server.abort();
        let _ = server.await;
    }

    #[tokio::test]
    async fn mp3_crash_helper() {
        let Some(dir) = std::env::var_os("MINT_MEDIA_CRASH_TEST_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let root = files::Root::new(&dir).unwrap();
        let converter = Arc::new(
            transcode::Converter::new(&dir.join("cache"), &dir.join("converter")).unwrap(),
        );
        let _ = converter
            .get(
                &root,
                MediaRoot::Indexed,
                "track.flac",
                ConvertedFormat::Mp3,
            )
            .await;
    }

    #[tokio::test]
    async fn mp3_crash_terminates_direct_child() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let cache = dir.0.join("cache");
        fs::create_dir(&cache).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.0.join("track.flac"), b"audio").unwrap();
        let pidfile = dir.0.join("pid");
        let script = dir.0.join("converter");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec /bin/sleep 30\n",
                pidfile.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        struct Helper(std::process::Child);
        impl Drop for Helper {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut helper = Helper(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::mp3_crash_helper"])
                .env("MINT_MEDIA_CRASH_TEST_DIR", &dir.0)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !pidfile.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid: libc::pid_t = fs::read_to_string(pidfile).unwrap().trim().parse().unwrap();
        helper.0.kill().unwrap();
        helper.0.wait().unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let state = fs::read_to_string(format!("/proc/{pid}/stat")).ok();
                if state.as_ref().is_none_or(|value| {
                    value
                        .rsplit_once(") ")
                        .is_some_and(|(_, rest)| rest.starts_with("Z "))
                }) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        if result.is_err() {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        result.unwrap();
        assert_eq!(fs::read_dir(cache).unwrap().count(), 0);
    }
}
