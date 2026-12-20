//! Purpose-bound uploads of the member's own audio; never acquires provider media.
use std::{path::PathBuf, sync::Arc};

/// Never derive Debug for secrets.
#[derive(Clone)]
pub struct UploadConfig {
    secret: Arc<str>,
    pub max_bytes: u64,
    ffprobe: PathBuf,
    ffmpeg: PathBuf,
}

impl UploadConfig {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        match std::env::var("MINT_API_SPOTIFY_UPLOAD").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("false") => return Ok(None),
            Ok("true") => {}
            _ => anyhow::bail!("MINT_API_SPOTIFY_UPLOAD must be true or false"),
        }
        anyhow::ensure!(cfg!(target_os = "linux"), "Spotify uploads require Linux");
        let secret = std::env::var("MINT_SIGNING_SECRET")?;
        anyhow::ensure!(
            secret.len() <= 4096 && secret.encode_utf16().count() >= 32,
            "Spotify upload signing secret has an invalid length"
        );
        let mb: u64 = std::env::var("MAX_UPLOAD_MB")
            .unwrap_or_else(|_| "200".into())
            .parse()?;
        anyhow::ensure!((1..=2048).contains(&mb), "MAX_UPLOAD_MB must be 1..2048");
        let tool = |name: &str, default: &str| -> anyhow::Result<PathBuf> {
            let path = PathBuf::from(std::env::var_os(name).unwrap_or_else(|| default.into()));
            anyhow::ensure!(
                path.is_absolute() && path.is_file(),
                "Upload audio tool unavailable"
            );
            Ok(path)
        };
        Ok(Some(Self {
            secret: secret.into(),
            max_bytes: mb * 1024 * 1024,
            ffprobe: tool("FFPROBE_PATH", "/usr/bin/ffprobe")?,
            ffmpeg: tool("FFMPEG_PATH", "/usr/bin/ffmpeg")?,
        }))
    }
}

#[cfg(target_os = "linux")]
mod upload_grant {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use hmac::{Hmac, Mac};
    use serde::Deserialize;
    use sha2::Sha256;
    use uuid::Uuid;

    const MAX_TOKEN_BYTES: usize = 4096;
    const MAX_SECRET_BYTES: usize = 4096;
    const SIGNATURE_BYTES: usize = 32;

    #[derive(Deserialize)]
    struct Envelope {
        #[serde(flatten)]
        claim: SpotifyUploadClaim,
        p: String,
        exp: f64,
    }

    #[derive(Clone, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct SpotifyUploadClaim {
        pub user_id: String,
        pub item_id: String,
    }

    fn valid_uuid(value: &str) -> bool {
        let bytes = value.as_bytes();
        bytes.len() == 36
            && bytes.iter().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    *b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
            && Uuid::parse_str(value).is_ok()
    }

    pub(super) fn verify_spotify_upload(
        token: &str,
        secret: &str,
        item_id: &str,
        now_ms: u64,
    ) -> Option<SpotifyUploadClaim> {
        if token.len() > MAX_TOKEN_BYTES
            || secret.len() > MAX_SECRET_BYTES
            || secret.encode_utf16().count() < 32
        {
            return None;
        }
        let (body, signature) = token.split_once('.')?;
        if body.is_empty() || signature.len() != 43 || body.contains('.') {
            return None;
        }
        // URL_SAFE_NO_PAD rejects padding, non-URL alphabet and noncanonical trailing bits.
        let sig = URL_SAFE_NO_PAD.decode(signature).ok()?;
        if sig.len() != SIGNATURE_BYTES {
            return None;
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
        mac.update(body.as_bytes());
        mac.verify_slice(&sig).ok()?;
        let payload = URL_SAFE_NO_PAD.decode(body).ok()?;
        let envelope: Envelope = serde_json::from_slice(&payload).ok()?;
        if envelope.p != "spotify-import-upload"
            || !envelope.exp.is_finite()
            || envelope.exp < now_ms as f64
            || envelope.exp > now_ms as f64 + 30.0 * 60.0 * 1000.0
            || !valid_uuid(item_id)
            || envelope.claim.item_id != item_id
            || !valid_uuid(&envelope.claim.user_id)
        {
            return None;
        }
        Some(envelope.claim)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{upload_grant::verify_spotify_upload, *};
    use crate::{error, storage_space, unavailable, State, IO_TIMEOUT};
    use axum::{
        extract::{Path, Request, State as AxumState},
        http::{header, Method, StatusCode},
        response::Response,
        Json,
    };
    use futures_util::StreamExt;
    use rand::RngCore;
    use serde_json::{json, Value};
    use sqlx::Row;
    use std::{
        ffi::CString,
        fs::File,
        io::{self, Seek, SeekFrom},
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        process::Stdio,
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::Semaphore,
        time::timeout,
    };
    use uuid::Uuid;

    static SLOTS: Semaphore = Semaphore::const_new(4);
    const PROBE_ARGS: &[&str] = &[
        "-v",
        "error",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "fd,pipe",
        "-fd",
        "0",
        "-show_entries",
        "format=format_name,duration:stream=index,codec_name,codec_type,width,height:stream_disposition=attached_pic",
        "-of",
        "json",
        "fd:",
    ];
    const DECODE_ARGS: &[&str] = &[
        "-nostdin",
        "-xerror",
        "-v",
        "error",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "fd,pipe",
        "-fd",
        "0",
        "-i",
        "fd:",
        "-map",
        "0:a:0",
        "-ac",
        "1",
        "-ar",
        "16000",
        "-c:a",
        "pcm_s16le",
        "-f",
        "s16le",
        "pipe:1",
    ];
    const PCM_BYTES_PER_SECOND: u64 = 16000 * 2;
    const ELIGIBLE: &str =
        "SELECT i.import_id,i.title,i.artists::text AS artists,i.album,i.duration_ms \
        FROM spotify_import_items i JOIN spotify_imports p ON p.id=i.import_id \
        JOIN spotify_import_sources s ON s.id=i.source_id AND s.import_id=p.id \
        JOIN users u ON u.id=p.user_id \
        WHERE i.id=$1 AND p.user_id=$2 AND u.status='active' AND i.kind='song' \
        AND i.status='failed' AND i.user_track_id IS NULL AND p.confirmed_at IS NOT NULL \
        AND p.status IN ('running','done') AND s.selected AND s.state='fetched' \
        AND s.kind IN ('liked','playlist')";

    fn conflict() -> Response {
        error(
            StatusCode::CONFLICT,
            "That failed import song is no longer available for upload.",
        )
    }

    // Every path component is opened without following symlinks; all writes are
    // descriptor-relative and names contain only server-generated UUIDs.
    struct PendingFile {
        root: OwnedFd,
        name: CString,
        final_name: Option<CString>,
        keep: bool,
    }

    fn open_dir(fd: i32, name: &str) -> io::Result<OwnedFd> {
        let name = CString::new(name)?;
        let result = unsafe {
            libc::openat(
                fd,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(result) })
    }

    impl PendingFile {
        fn create(root: &std::path::Path, id: Uuid) -> io::Result<(Self, File)> {
            let path = root.to_str().ok_or(io::ErrorKind::InvalidInput)?;
            if !path.starts_with('/') || path.contains('\\') || path.chars().any(char::is_control) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let mut dir = open_dir(libc::AT_FDCWD, "/")?;
            for part in path[1..].split('/') {
                if part.is_empty() || matches!(part, "." | "..") {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                dir = open_dir(dir.as_raw_fd(), part)?;
            }
            let name = CString::new(format!(".{id}.spotify-upload"))?;
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((
                Self {
                    root: dir,
                    name,
                    final_name: None,
                    keep: false,
                },
                unsafe { File::from_raw_fd(fd) },
            ))
        }

        fn publish(&mut self, name: String) -> io::Result<()> {
            let new = CString::new(name)?;
            if unsafe {
                libc::linkat(
                    self.root.as_raw_fd(),
                    self.name.as_ptr(),
                    self.root.as_raw_fd(),
                    new.as_ptr(),
                    0,
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            self.final_name = Some(new);
            if unsafe { libc::fsync(self.root.as_raw_fd()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for PendingFile {
        fn drop(&mut self) {
            for name in
                std::iter::once(&self.name).chain(self.final_name.iter().filter(|_| !self.keep))
            {
                if unsafe { libc::unlinkat(self.root.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                    eprintln!("Spotify upload temporary-file cleanup failed");
                }
            }
        }
    }

    fn audio_child(
        file: &File,
        executable: &std::path::Path,
        args: &[&str],
    ) -> Result<tokio::process::Child, Response> {
        // Reopen rather than dup: each child owns an independent seek offset.
        let mut input =
            File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|_| unavailable())?;
        input.seek(SeekFrom::Start(0)).map_err(|_| unavailable())?;
        tokio::process::Command::new(executable)
            .args(args)
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| unavailable())
    }

    async fn command(
        file: &File,
        executable: &std::path::Path,
        args: &[&str],
    ) -> Result<Vec<u8>, Response> {
        let mut child = audio_child(file, executable, args)?;
        let mut output = child.stdout.take().ok_or_else(unavailable)?;
        let operation = async {
            let mut bytes = Vec::new();
            (&mut output)
                .take(65537)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| unavailable())?;
            if bytes.len() > 65536 {
                return Err(error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "Audio metadata exceeds its limit.",
                ));
            }
            let status = child.wait().await.map_err(|_| unavailable())?;
            if !status.success() {
                return Err(error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "The file could not be validated as audio.",
                ));
            }
            Ok(bytes)
        };
        timeout(Duration::from_secs(120), operation)
            .await
            .map_err(|_| error(StatusCode::GATEWAY_TIMEOUT, "Audio validation timed out."))?
    }

    async fn count_decoded_bytes(
        file: &File,
        executable: &std::path::Path,
        args: &[&str],
        max_bytes: u64,
    ) -> Result<u64, Response> {
        let mut child = audio_child(file, executable, args)?;
        let mut output = child.stdout.take().ok_or_else(unavailable)?;
        let operation = async {
            let mut bytes = 0u64;
            let mut chunk = [0u8; 8192];
            loop {
                let count = output.read(&mut chunk).await.map_err(|_| unavailable())?;
                if count == 0 {
                    break;
                }
                bytes += count as u64;
                if bytes > max_bytes {
                    return Err(error(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Decoded media exceeds its output limit.",
                    ));
                }
            }
            if !child.wait().await.map_err(|_| unavailable())?.success() || bytes == 0 {
                return Err(error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "The file could not be decoded.",
                ));
            }
            Ok(bytes)
        };
        timeout(Duration::from_secs(120), operation)
            .await
            .map_err(|_| error(StatusCode::GATEWAY_TIMEOUT, "Audio validation timed out."))?
    }

    async fn decoded_duration(file: &File, executable: &std::path::Path) -> Result<f64, Response> {
        let bytes =
            count_decoded_bytes(file, executable, DECODE_ARGS, 7200 * PCM_BYTES_PER_SECOND).await?;
        if bytes % 2 != 0 {
            return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Invalid decoded audio samples.",
            ));
        }
        Ok(bytes as f64 / PCM_BYTES_PER_SECOND as f64)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Cover {
        index: u32,
        width: u32,
        height: u32,
    }

    struct AudioMetadata {
        codec: String,
        ext: &'static str,
        cover: Option<Cover>,
    }

    fn cover_metadata(stream: &Value, stream_count: usize) -> Option<Cover> {
        if stream.get("codec_type")?.as_str()? != "video"
            || !matches!(stream.get("codec_name")?.as_str()?, "mjpeg" | "png")
            || stream.get("disposition")?.get("attached_pic")?.as_i64()? != 1
        {
            return None;
        }
        let index = stream.get("index")?.as_u64()?;
        let width = stream.get("width")?.as_u64()?;
        let height = stream.get("height")?.as_u64()?;
        if index >= stream_count as u64
            || !(1..=2048).contains(&width)
            || !(1..=2048).contains(&height)
        {
            return None;
        }
        Some(Cover {
            index: index as u32,
            width: width as u32,
            height: height as u32,
        })
    }

    fn valid_cover_packets(value: &Value) -> bool {
        let Some(packets) = value.get("packets").and_then(Value::as_array) else {
            return false;
        };
        if packets.len() != 1 {
            return false;
        }
        packets[0]
            .get("size")
            .and_then(Value::as_str)
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| (1..=2 * 1024 * 1024).contains(&n))
    }

    async fn validate_cover(
        file: &File,
        config: &UploadConfig,
        cover: Cover,
    ) -> Result<(), Response> {
        let index = cover.index.to_string();
        let packets = command(
            file,
            &config.ffprobe,
            &[
                "-v",
                "error",
                "-max_alloc",
                "67108864",
                "-protocol_whitelist",
                "fd,pipe",
                "-fd",
                "0",
                "-select_streams",
                &index,
                "-show_packets",
                "-show_entries",
                "packet=size",
                "-of",
                "json",
                "fd:",
            ],
        )
        .await?;
        let packets = serde_json::from_slice(&packets).map_err(|_| {
            error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Invalid attached artwork metadata.",
            )
        })?;
        if !valid_cover_packets(&packets) {
            return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Attached artwork must be one bounded image packet.",
            ));
        }
        let map = format!("0:{index}");
        let expected_bytes = u64::from(cover.width) * u64::from(cover.height) * 3;
        let bytes = count_decoded_bytes(
            file,
            &config.ffmpeg,
            &[
                "-nostdin",
                "-xerror",
                "-v",
                "error",
                "-threads",
                "1",
                "-filter_threads",
                "1",
                "-max_alloc",
                "67108864",
                "-protocol_whitelist",
                "fd,pipe",
                "-fd",
                "0",
                "-i",
                "fd:",
                "-map",
                &map,
                "-frames:v",
                "2",
                "-pix_fmt",
                "rgb24",
                "-threads:v",
                "1",
                "-f",
                "rawvideo",
                "pipe:1",
            ],
            expected_bytes,
        )
        .await?;
        if bytes != expected_bytes {
            return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Attached artwork must decode to exactly one image.",
            ));
        }
        Ok(())
    }

    fn valid_duration(duration: f64, expected_ms: Option<i32>) -> bool {
        if !duration.is_finite() || !(10.0..=7200.0).contains(&duration) {
            return false;
        }
        if let Some(ms) = expected_ms.filter(|ms| *ms > 0) {
            let expected = f64::from(ms) / 1000.0;
            if (duration - expected).abs() > (expected * 0.15).max(20.0) {
                return false;
            }
        }
        true
    }

    fn metadata(value: &Value) -> Option<AudioMetadata> {
        let streams = value.get("streams")?.as_array()?;
        if !(1..=2).contains(&streams.len()) {
            return None;
        }
        let mut audio = None;
        let mut cover = None;
        for stream in streams {
            if stream.get("codec_type")?.as_str()? == "audio" {
                if audio.replace(stream).is_some() {
                    return None;
                }
            } else {
                if cover
                    .replace(cover_metadata(stream, streams.len())?)
                    .is_some()
                {
                    return None;
                }
            }
        }
        let codec = audio?.get("codec_name")?.as_str()?;
        let format = value.get("format")?.get("format_name")?.as_str()?;
        let ext = match (codec, format) {
            ("mp3", "mp3") => "mp3",
            ("flac", "flac") => "flac",
            ("aac" | "alac", "mov,mp4,m4a,3gp,3g2,mj2") => "m4a",
            ("aac", "aac") => "aac",
            ("opus" | "vorbis" | "flac", "ogg") => "ogg",
            (c, "wav") if c.starts_with("pcm_") => "wav",
            (c, "aiff") if c.starts_with("pcm_") => "aiff",
            _ => return None,
        };
        Some(AudioMetadata {
            codec: codec.into(),
            ext,
            cover,
        })
    }

    /// The codec, file ending and length in seconds of a sound file, or `None` when Mint can't play it.
    pub(crate) async fn inspect(file: &File) -> Option<(String, &'static str, f64)> {
        let tool = |name: &str, usual: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| usual.into()));
        let probe = command(file, &tool("FFPROBE_PATH", "/usr/bin/ffprobe"), PROBE_ARGS).await.ok()?;
        let mut value: Value = serde_json::from_slice(&probe).ok()?;
        // Pictures of any size may come along; Mint shows the plugin's own.
        value["streams"].as_array_mut()?.retain(|stream| stream["codec_type"] == "audio");
        let AudioMetadata { codec, ext, .. } = metadata(&value)?;
        let seconds = decoded_duration(file, &tool("FFMPEG_PATH", "/usr/bin/ffmpeg")).await.ok()?;
        (seconds >= 1.0).then_some((codec, ext, seconds))
    }

    async fn stream_audio<F, Fut>(
        file: &mut tokio::fs::File,
        body: axum::body::Body,
        max_bytes: u64,
        declared: Option<u64>,
        mut check: F,
    ) -> Result<u64, Response>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<(), Response>>,
    {
        let mut body = body.into_data_stream();
        let mut bytes = 0u64;
        let mut checked = tokio::time::Instant::now();
        while let Some(chunk) = timeout(Duration::from_secs(30), body.next())
            .await
            .map_err(|_| error(StatusCode::REQUEST_TIMEOUT, "Upload stalled."))?
        {
            let chunk = chunk.map_err(|_| error(StatusCode::BAD_REQUEST, "Upload interrupted."))?;
            bytes = bytes
                .checked_add(chunk.len() as u64)
                .ok_or_else(unavailable)?;
            if bytes > max_bytes {
                return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "File too large."));
            }
            file.write_all(&chunk).await.map_err(|_| unavailable())?;
            if checked.elapsed() > Duration::from_secs(5) {
                check().await?;
                checked = tokio::time::Instant::now();
            }
        }
        if bytes < 65536 {
            return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "File too small to be a song.",
            ));
        }
        if declared.is_some_and(|n| n != bytes) {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "Upload length did not match.",
            ));
        }
        Ok(bytes)
    }

    async fn receive(
        state: &State,
        config: &UploadConfig,
        id: &str,
        request: Request,
    ) -> Result<Value, Response> {
        let token = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.to_owned());
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let claim = token
            .as_deref()
            .and_then(|token| verify_spotify_upload(token, &config.secret, id, now))
            .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Invalid or expired upload token."))?;
        let item_id = Uuid::parse_str(id).map_err(|_| conflict())?;
        let user_id = Uuid::parse_str(&claim.user_id).map_err(|_| conflict())?;
        let root = state.acquired_dir.as_ref().ok_or_else(unavailable)?;
        if storage_space(state).await.is_some_and(|space| space.full()) {
            return Err(error(
                StatusCode::INSUFFICIENT_STORAGE,
                "Mint is out of storage space. Try again later.",
            ));
        }
        let declared = request
            .headers()
            .get(header::CONTENT_LENGTH)
            .map(|v| v.to_str().ok().and_then(|v| v.parse::<u64>().ok()));
        if declared == Some(None) {
            return Err(error(StatusCode::BAD_REQUEST, "Invalid upload length."));
        }
        if declared.flatten().is_some_and(|v| v > config.max_bytes) {
            return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "File too large."));
        }
        let item = timeout(
            IO_TIMEOUT,
            sqlx::query(ELIGIBLE)
                .bind(item_id)
                .bind(user_id)
                .fetch_optional(&state.db),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?
        .ok_or_else(conflict)?;
        let mut random = [0; 16];
        rand::rngs::OsRng.fill_bytes(&mut random);
        let track_id = Uuid::from_bytes(random);
        let (mut pending, file) = PendingFile::create(root, track_id).map_err(|_| unavailable())?;
        let mut file = tokio::fs::File::from_std(file);
        let bytes = stream_audio(
            &mut file,
            request.into_body(),
            config.max_bytes,
            declared.flatten(),
            || async {
                let active = timeout(
                    IO_TIMEOUT,
                    sqlx::query(ELIGIBLE)
                        .bind(item_id)
                        .bind(user_id)
                        .fetch_optional(&state.db),
                )
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
                if active.is_none() {
                    return Err(conflict());
                }
                Ok(())
            },
        )
        .await?;
        file.sync_all().await.map_err(|_| unavailable())?;
        let file = file.into_std().await;
        let probe = command(&file, &config.ffprobe, PROBE_ARGS).await?;
        let value = serde_json::from_slice(&probe)
            .map_err(|_| error(StatusCode::UNPROCESSABLE_ENTITY, "Invalid audio metadata."))?;
        let AudioMetadata { codec, ext, cover } = metadata(&value).ok_or_else(|| {
            error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Audio format or attached artwork is unsupported.",
            )
        })?;
        if let Some(cover) = cover {
            validate_cover(&file, config, cover).await?;
        }
        let duration = decoded_duration(&file, &config.ffmpeg).await?;
        if !valid_duration(duration, item.get("duration_ms")) {
            return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Decoded audio duration does not match the song.",
            ));
        }
        let mut tx = state.db.begin().await.map_err(|_| unavailable())?;
        sqlx::query("SET LOCAL lock_timeout='5s';")
            .execute(&mut *tx)
            .await
            .map_err(|_| unavailable())?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,784))")
            .bind(format!("import-item:{item_id}"))
            .execute(&mut *tx)
            .await
            .map_err(|_| unavailable())?;
        let locked = format!("{ELIGIBLE} FOR UPDATE OF i,p,s FOR SHARE OF u");
        let current = sqlx::query(&locked)
            .bind(item_id)
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(conflict)?;
        // Prevent acceptance when relevant metadata changed while streaming.
        if current.get::<Option<i32>, _>("duration_ms") != item.get::<Option<i32>, _>("duration_ms")
        {
            return Err(conflict());
        }
        if token
            .as_deref()
            .and_then(|token| {
                verify_spotify_upload(
                    token,
                    &config.secret,
                    id,
                    chrono::Utc::now().timestamp_millis().max(0) as u64,
                )
            })
            .is_none()
        {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "Upload token expired before acceptance.",
            ));
        }
        let name = format!("{track_id}.{ext}");
        pending.publish(name.clone()).map_err(|_| unavailable())?;
        let path = root.join(name).to_str().ok_or_else(unavailable)?.to_owned();
        let artists: Vec<String> =
            serde_json::from_str(current.get::<&str, _>("artists")).map_err(|_| unavailable())?;
        sqlx::query("INSERT INTO tracks(id,title,artist,album,duration_sec,source,stage,progress,detail,file_path,bytes,codec) \
            VALUES($1,$2,$3,$4,$5,'upload','ready',100,'Uploaded for a Spotify import',$6,$7,$8)")
            .bind(track_id).bind(current.get::<String, _>("title")).bind(artists.join(", "))
            .bind(current.get::<Option<String>, _>("album")).bind(duration.round() as i32).bind(path).bind(bytes as i64).bind(&codec)
            .execute(&mut *tx).await.map_err(|_| unavailable())?;
        sqlx::query("UPDATE spotify_import_items SET status='pending',user_track_id=$2,user_youtube_video_id=NULL, \
            attempts=0,first_attempt_at=NULL,next_attempt_at=clock_timestamp(),reason=NULL,claimed_until=NULL,updated_at=clock_timestamp() WHERE id=$1")
            .bind(item_id).bind(track_id).execute(&mut *tx).await.map_err(|_| unavailable())?;
        sqlx::query(
            "UPDATE spotify_imports SET status='running',updated_at=clock_timestamp() WHERE id=$1",
        )
        .bind(current.get::<Uuid, _>("import_id"))
        .execute(&mut *tx)
        .await
        .map_err(|_| unavailable())?;
        // A lost commit acknowledgement is ambiguous: preserve the durable file
        // rather than potentially deleting audio referenced by a committed row.
        pending.keep = true;
        tx.commit().await.map_err(|_| unavailable())?;
        Ok(json!({"ok":true,"bytes":bytes,"codec":codec,"durationSec":duration}))
    }

    pub(crate) async fn handle(
        AxumState(state): AxumState<State>,
        Path(id): Path<String>,
        request: Request,
    ) -> Response {
        let mut response = if request.method() == Method::OPTIONS {
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(axum::body::Body::empty())
                .unwrap()
        } else if request.method() != Method::PUT {
            error(StatusCode::METHOD_NOT_ALLOWED, "Use PUT to upload audio.")
        } else if let Ok(Some(config)) = UploadConfig::from_env() {
            match SLOTS.try_acquire() {
                Err(_) => error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many uploads. Try again later.",
                ),
                Ok(_permit) => match timeout(
                    Duration::from_secs(600),
                    receive(&state, &config, &id, request),
                )
                .await
                {
                    Ok(Ok(value)) => Json(value).into_response(),
                    Ok(Err(response)) => response,
                    Err(_) => error(StatusCode::REQUEST_TIMEOUT, "Upload timed out."),
                },
            }
        } else {
            unavailable()
        };
        for (name, value) in [
            ("access-control-allow-origin", "*"),
            ("access-control-allow-methods", "PUT, OPTIONS"),
            (
                "access-control-allow-headers",
                "authorization, content-type",
            ),
            ("cache-control", "no-store"),
        ] {
            response.headers_mut().insert(
                axum::http::HeaderName::from_static(name),
                axum::http::HeaderValue::from_static(value),
            );
        }
        response
    }

    use axum::response::IntoResponse;

    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn receiver_preflight_and_method_errors_are_private() {
            use tower::ServiceExt;
            let router = axum::Router::new()
                .route("/ingest/spotify-import/{id}", axum::routing::any(handle))
                .with_state(crate::tests::test_state());
            for (method, status) in [
                (Method::OPTIONS, StatusCode::NO_CONTENT),
                (Method::GET, StatusCode::METHOD_NOT_ALLOWED),
            ] {
                let response = router
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri("/ingest/spotify-import/12345678-1234-abcd-ffff-1234567890ab")
                            .body(axum::body::Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), status);
                assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
                assert_eq!(
                    response
                        .headers()
                        .get("access-control-allow-methods")
                        .unwrap(),
                    "PUT, OPTIONS"
                );
                assert!(!response
                    .headers()
                    .contains_key("access-control-allow-credentials"));
            }
        }

        #[tokio::test]
        async fn missing_or_invalid_bearer_is_rejected_before_database_and_file_access() {
            let config = UploadConfig {
                secret: Arc::from("test-signing-secret-0123456789abcdef"),
                max_bytes: 200 * 1024 * 1024,
                ffprobe: "/usr/bin/ffprobe".into(),
                ffmpeg: "/usr/bin/ffmpeg".into(),
            };
            for authorization in [None, Some("Bearer /private/token"), Some("Basic token")] {
                let mut request = Request::builder().method(Method::PUT);
                if let Some(value) = authorization {
                    request = request.header(header::AUTHORIZATION, value);
                }
                let response = receive(
                    &crate::tests::test_state(),
                    &config,
                    "12345678-1234-abcd-ffff-1234567890ab",
                    request.body(axum::body::Body::empty()).unwrap(),
                )
                .await
                .unwrap_err();
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                assert!(!std::str::from_utf8(&body)
                    .unwrap()
                    .contains("/private/token"));
            }
        }

        #[test]
        fn validates_container_codec_and_duration_not_extension() {
            let valid = json!({"format":{"format_name":"mp3","duration":"180"},"streams":[{"codec_name":"mp3","codec_type":"audio"}]});
            assert_eq!(metadata(&valid).unwrap().ext, "mp3");
            assert!(valid_duration(180.0, Some(180000)));
            assert!(!valid_duration(180.0, Some(300000)));
            for duration in ["NaN", "inf", "9", "7201", "-5"] {
                assert!(!valid_duration(duration.parse().unwrap(), None));
            }
            let mut bad = valid.clone();
            bad["format"]["format_name"] = json!("hls");
            assert!(metadata(&bad).is_none());
            bad = valid.clone();
            bad["streams"] = json!([{"codec_name":"mp3"},{"codec_name":"mp3"}]);
            assert!(metadata(&bad).is_none());
            bad = valid.clone();
            bad["streams"][0]["codec_type"] = json!("video");
            assert!(metadata(&bad).is_none());
        }

        #[test]
        fn attached_picture_policy_rejects_video_extra_streams_and_unbounded_images() {
            let cover = json!({"index":1,"codec_type":"video","codec_name":"mjpeg","width":64,"height":64,
                "disposition":{"attached_pic":1}});
            let audio = json!({"index":0,"codec_type":"audio","codec_name":"mp3"});
            let valid =
                json!({"format":{"format_name":"mp3","duration":"12"},"streams":[audio,cover]});
            assert!(metadata(&valid).unwrap().cover.is_some());
            for (field, bad) in [
                ("codec_name", json!("mpeg4")),
                ("width", json!(0)),
                ("width", json!(2049)),
                ("height", json!(2049)),
                ("index", json!(2)),
                ("codec_type", json!("subtitle")),
            ] {
                let mut value = valid.clone();
                value["streams"][1][field] = bad;
                assert!(metadata(&value).is_none());
            }
            for flag in [json!(0), json!(2), json!(true), Value::Null] {
                let mut value = valid.clone();
                value["streams"][1]["disposition"]["attached_pic"] = flag;
                assert!(metadata(&value).is_none());
            }
            let mut extra = valid.clone();
            extra["streams"].as_array_mut().unwrap().push(cover);
            assert!(metadata(&extra).is_none());
            assert!(valid_cover_packets(
                &json!({"packets":[{"size":"2097152"}]})
            ));
            for value in [
                json!({"packets":[]}),
                json!({"packets":[{"size":"0"}]}),
                json!({"packets":[{"size":"2097153"}]}),
                json!({"packets":[{"size":"-1"}]}),
                json!({"packets":[{"size":"32"},{"size":"32"}]}),
            ] {
                assert!(!valid_cover_packets(&value));
            }
        }

        #[test]
        fn rooted_upload_rejects_symlinks_and_cleans_cancelled_files() {
            let mut random = [0; 16];
            rand::rngs::OsRng.fill_bytes(&mut random);
            let id = Uuid::from_bytes(random);
            let root = std::env::temp_dir().join(format!("mint-upload-test-{id}"));
            std::fs::create_dir(&root).unwrap();
            let (mut pending, file) = PendingFile::create(&root, id).unwrap();
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            assert!(PendingFile::create(&root, id).is_err());
            pending.publish(format!("{id}.mp3")).unwrap();
            drop(file);
            drop(pending);
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            let link = root.with_extension("link");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            assert!(PendingFile::create(&link, id).is_err());
            std::fs::remove_file(link).unwrap();
            std::fs::remove_dir(root).unwrap();
        }

        #[tokio::test]
        async fn streaming_caps_undeclared_chunks_and_checks_actual_length() {
            let mut random = [0; 16];
            rand::rngs::OsRng.fill_bytes(&mut random);
            let id = Uuid::from_bytes(random);
            let root = std::env::temp_dir().join(format!("mint-upload-stream-test-{id}"));
            std::fs::create_dir(&root).unwrap();
            let (pending, file) = PendingFile::create(&root, id).unwrap();
            let mut file = tokio::fs::File::from_std(file);
            let chunks = futures_util::stream::iter([
                Ok::<_, io::Error>(vec![0u8; 40000]),
                Ok(vec![0u8; 40000]),
            ]);
            let response = stream_audio(
                &mut file,
                axum::body::Body::from_stream(chunks),
                70000,
                None,
                || async { Ok(()) },
            )
            .await
            .unwrap_err();
            assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
            // Tokio may still be writing the last chunk in the background.
            tokio::io::AsyncWriteExt::flush(&mut file).await.unwrap();
            assert_eq!(file.metadata().await.unwrap().len(), 40000);
            for (length, declared, status) in [
                (65535, None, StatusCode::UNPROCESSABLE_ENTITY),
                (65536, Some(65537), StatusCode::BAD_REQUEST),
            ] {
                file.set_len(0).await.unwrap();
                let result = stream_audio(
                    &mut file,
                    axum::body::Body::from(vec![0u8; length]),
                    70000,
                    declared,
                    || async { Ok(()) },
                )
                .await
                .unwrap_err();
                assert_eq!(result.status(), status);
            }
            drop(file);
            drop(pending);
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            std::fs::remove_dir(root).unwrap();
        }

        #[tokio::test]
        async fn actual_audio_probe_and_decode_reject_corrupt_input() {
            let mut random = [0; 16];
            rand::rngs::OsRng.fill_bytes(&mut random);
            let id = Uuid::from_bytes(random);
            let root = std::env::temp_dir().join(format!("mint-upload-audio-test-{id}"));
            std::fs::create_dir(&root).unwrap();
            let (pending, file) = PendingFile::create(&root, id).unwrap();
            let status = std::process::Command::new("/usr/bin/ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=12",
                    "-f",
                    "wav",
                    "-y",
                ])
                .arg(root.join(pending.name.to_str().unwrap()))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            let output = command(&file, std::path::Path::new("/usr/bin/ffprobe"), PROBE_ARGS)
                .await
                .expect("ffprobe must support the fd protocol");
            let value = serde_json::from_slice(&output).unwrap();
            assert!(metadata(&value).is_some());
            let decoded = decoded_duration(&file, std::path::Path::new("/usr/bin/ffmpeg"))
                .await
                .unwrap();
            assert!(valid_duration(decoded, Some(12000)));
            file.set_len(0).unwrap();
            assert!(command(
                &file,
                std::path::Path::new("/usr/bin/ffprobe"),
                &[
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "fd,pipe",
                    "-fd",
                    "0",
                    "-of",
                    "json",
                    "fd:",
                ]
            )
            .await
            .is_err());
            drop(file);
            drop(pending);
            std::fs::remove_dir(root).unwrap();
        }

        fn generated_fixture(args: &[&str]) -> (PathBuf, PendingFile, File) {
            let mut random = [0; 16];
            rand::rngs::OsRng.fill_bytes(&mut random);
            let id = Uuid::from_bytes(random);
            let root = std::env::temp_dir().join(format!("mint-upload-regression-test-{id}"));
            std::fs::create_dir(&root).unwrap();
            let (pending, file) = PendingFile::create(&root, id).unwrap();
            let status = std::process::Command::new("/usr/bin/ffmpeg")
                .args(["-v", "error", "-y"])
                .args(args)
                .arg(root.join(pending.name.to_str().unwrap()))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            (root, pending, file)
        }

        #[tokio::test]
        async fn actual_mp3_and_m4a_static_jpeg_and_png_covers_remain_supported() {
            let config = UploadConfig {
                secret: Arc::from("test-signing-secret-0123456789abcdef"),
                max_bytes: 200 * 1024 * 1024,
                ffprobe: "/usr/bin/ffprobe".into(),
                ffmpeg: "/usr/bin/ffmpeg".into(),
            };
            for (format, audio_codec, image_codec) in [
                ("mp3", "libmp3lame", "mjpeg"),
                ("mp3", "libmp3lame", "png"),
                ("mp4", "aac", "mjpeg"),
                ("mp4", "aac", "png"),
            ] {
                let (root, pending, source) = generated_fixture(&[
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=12",
                    "-c:a",
                    audio_codec,
                    "-f",
                    format,
                ]);
                let create = || {
                    let mut random = [0; 16];
                    rand::rngs::OsRng.fill_bytes(&mut random);
                    PendingFile::create(&root, Uuid::from_bytes(random)).unwrap()
                };
                let (image_pending, image) = create();
                let status = std::process::Command::new("/usr/bin/ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=blue:s=64x64:r=1:d=1",
                        "-frames:v",
                        "1",
                        "-c:v",
                        image_codec,
                        "-f",
                        "image2pipe",
                        "pipe:1",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(image.try_clone().unwrap()))
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success());
                let (covered_pending, file) = create();
                let status = std::process::Command::new("/usr/bin/ffmpeg")
                    .args(["-v", "error", "-y", "-i"])
                    .arg(root.join(pending.name.to_str().unwrap()))
                    .args(["-f", "image2pipe", "-c:v", image_codec, "-i"])
                    .arg(root.join(image_pending.name.to_str().unwrap()))
                    .args([
                        "-map",
                        "0:a:0",
                        "-map",
                        "1:v:0",
                        "-c:a",
                        "copy",
                        "-c:v",
                        "copy",
                        "-disposition:v",
                        "attached_pic",
                        "-f",
                        format,
                    ])
                    .arg(root.join(covered_pending.name.to_str().unwrap()))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success());
                let output = command(&file, &config.ffprobe, PROBE_ARGS).await.unwrap();
                let value: Value = serde_json::from_slice(&output).unwrap();
                let info = metadata(&value).expect("bounded attached cover metadata");
                let cover = info.cover.expect("one attached image");
                assert_eq!((cover.width, cover.height), (64, 64));
                validate_cover(&file, &config, cover)
                    .await
                    .expect("one bounded decoded image");
                let duration = decoded_duration(&file, &config.ffmpeg).await.unwrap();
                assert!(
                    valid_duration(duration, Some(12000)),
                    "{format}/{image_codec}: {duration}s"
                );
                drop(file);
                drop(covered_pending);
                drop(image);
                drop(image_pending);
                drop(source);
                drop(pending);
                std::fs::remove_dir(root).unwrap();
            }
        }

        #[tokio::test]
        async fn vbr_mp3_without_xing_uses_measured_duration_not_container_estimate() {
            let (root, pending, file) = generated_fixture(&[
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=r=44100:d=110:seed=1",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=mono:d=10",
                "-filter_complex",
                "[0:a][1:a]concat=n=2:v=0:a=1[a]",
                "-map",
                "[a]",
                "-q:a",
                "2",
                "-write_xing",
                "0",
                "-f",
                "mp3",
            ]);
            let output = command(&file, std::path::Path::new("/usr/bin/ffprobe"), PROBE_ARGS)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&output).unwrap();
            assert!(metadata(&value).is_some());
            let reported: f64 = value["format"]["duration"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            let decoded = decoded_duration(&file, std::path::Path::new("/usr/bin/ffmpeg"))
                .await
                .unwrap();
            assert!((decoded - 120.0).abs() < 0.1);
            assert!(
                (decoded - reported).abs() > (reported * 0.01).max(1.0),
                "fixture must reproduce rejection by the former estimate-agreement check"
            );
            assert!(valid_duration(decoded, Some(120000)));
            drop(file);
            drop(pending);
            std::fs::remove_dir(root).unwrap();
        }

        #[tokio::test]
        async fn forged_flac_sample_count_cannot_replace_decoded_duration() {
            use std::io::{Read, Write};
            for (actual, expected) in [(12, Some(180000)), (8, None)] {
                let sine = format!("sine=frequency=440:duration={actual}");
                let (root, pending, mut file) =
                    generated_fixture(&["-f", "lavfi", "-i", &sine, "-ar", "44100", "-f", "flac"]);
                // FLAC STREAMINFO's low 36 bits declare samples independently of frames.
                file.seek(SeekFrom::Start(18)).unwrap();
                let mut info = [0u8; 8];
                file.read_exact(&mut info).unwrap();
                let bits = (u64::from_be_bytes(info) & !((1u64 << 36) - 1)) | (44100 * 180);
                file.seek(SeekFrom::Start(18)).unwrap();
                file.write_all(&bits.to_be_bytes()).unwrap();
                file.sync_all().unwrap();
                let output = command(&file, std::path::Path::new("/usr/bin/ffprobe"), PROBE_ARGS)
                    .await
                    .unwrap();
                let value = serde_json::from_slice(&output).unwrap();
                assert!(metadata(&value).is_some());
                let reported: f64 = value["format"]["duration"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!((reported - 180.0).abs() < 0.01);
                let decoded = decoded_duration(&file, std::path::Path::new("/usr/bin/ffmpeg"))
                    .await
                    .unwrap();
                assert!((decoded - f64::from(actual)).abs() < 0.01);
                assert!(!valid_duration(decoded, expected));
                drop(file);
                drop(pending);
                std::fs::remove_dir(root).unwrap();
            }
        }

        #[tokio::test]
        async fn mp4_video_stream_is_not_hidden_by_audio_selection() {
            let (root, pending, file) = generated_fixture(&[
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=12",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:r=1:d=12",
                "-map",
                "0:a:0",
                "-map",
                "1:v:0",
                "-c:a",
                "aac",
                "-c:v",
                "mpeg4",
                "-f",
                "mp4",
            ]);
            let old = command(
                &file,
                std::path::Path::new("/usr/bin/ffprobe"),
                &[
                    "-v",
                    "error",
                    "-max_alloc",
                    "67108864",
                    "-protocol_whitelist",
                    "fd,pipe",
                    "-fd",
                    "0",
                    "-select_streams",
                    "a",
                    "-show_entries",
                    "format=format_name,duration:stream=codec_name",
                    "-of",
                    "json",
                    "fd:",
                ],
            )
            .await
            .unwrap();
            let old: Value = serde_json::from_slice(&old).unwrap();
            assert_eq!(old["streams"].as_array().unwrap().len(), 1);
            assert_eq!(old["streams"][0]["codec_name"], "aac");
            let output = command(&file, std::path::Path::new("/usr/bin/ffprobe"), PROBE_ARGS)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(value["streams"].as_array().unwrap().len(), 2);
            assert!(value["streams"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["codec_type"] == "video"));
            assert!(metadata(&value).is_none());
            let config = UploadConfig {
                secret: Arc::from("test-signing-secret-0123456789abcdef"),
                max_bytes: 200 * 1024 * 1024,
                ffprobe: "/usr/bin/ffprobe".into(),
                ffmpeg: "/usr/bin/ffmpeg".into(),
            };
            assert!(validate_cover(
                &file,
                &config,
                Cover {
                    index: 1,
                    width: 64,
                    height: 64
                }
            )
            .await
            .is_err());
            drop(file);
            drop(pending);
            std::fs::remove_dir(root).unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::{handle, inspect};

#[cfg(not(target_os = "linux"))]
pub(crate) async fn handle() -> axum::response::Response {
    crate::unavailable()
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn inspect(_: &std::fs::File) -> Option<(String, &'static str, f64)> {
    None
}
