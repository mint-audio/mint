use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use anyhow::{anyhow, bail, Result};
use mint_pipeline_index::{
    analysis_media::{AnalysisMedia, MediaRoots, MAX_ORIGINAL_BYTES},
    analysis_worker::{self, DecoderLimits, DecoderTools, WorkerConfig},
    proto::analysis_media_client::AnalysisMediaClient,
};
use sqlx::{postgres::PgConnectOptions, postgres::PgPoolOptions, ConnectOptions};
use tokio::{sync::watch, time::timeout};
use tonic::transport::{ClientTlsConfig, Endpoint};
use url::Url;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

unsafe extern "C" {
    fn geteuid() -> u32;
}

pub(crate) struct Options {
    database: String,
    media: Url,
    scratch: PathBuf,
    worker: WorkerConfig,
}

struct Values {
    database: String,
    media: String,
    indexed: PathBuf,
    acquired: Option<PathBuf>,
    cache: Option<PathBuf>,
    ffmpeg: Option<PathBuf>,
    ffprobe: Option<PathBuf>,
    concurrency: Option<String>,
    remote_only: Option<String>,
    models: Option<PathBuf>,
}

fn concurrency(value: Option<&str>) -> Result<usize> {
    match value {
        None => Ok(1),
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|value| (1..=4).contains(value))
            .ok_or_else(|| anyhow!("ANALYSIS_CONCURRENCY must be an integer from 1 to 4")),
    }
}

fn remote_only(value: Option<&str>) -> Result<bool> {
    match value {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        _ => bail!("ANALYSIS_REMOTE_ONLY must be true or false"),
    }
}

fn absolute_path(path: &Path) -> bool {
    let Some(value) = path.to_str() else {
        return false;
    };
    let Some(rest) = value.strip_prefix('/') else {
        return false;
    };
    value.len() <= 4096
        && !value.contains('\\')
        && !value.chars().any(char::is_control)
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part.len() <= 255)
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn scratch_directory(path: &Path, indexed: &Path, acquired: Option<&Path>) -> Result<()> {
    if !absolute_path(path)
        || overlaps(path, indexed)
        || acquired.is_some_and(|root| overlaps(path, root))
    {
        bail!("invalid analysis scratch directory");
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| anyhow!("analysis scratch directory unavailable"))?;
    if !metadata.is_dir()
        || metadata.mode() & 0o7777 != 0o700
        || metadata.uid() != unsafe { geteuid() }
    {
        bail!("analysis scratch directory must be private and owned by the runtime user");
    }
    Ok(())
}

pub(super) fn executable(path: &Path, name: &str) -> Result<()> {
    if !absolute_path(path) {
        bail!("{name} must be an absolute executable path");
    }
    let metadata = fs::metadata(path).map_err(|_| anyhow!("{name} is unavailable"))?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        bail!("{name} is not an executable file");
    }
    Ok(())
}

fn media_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).map_err(|_| anyhow!("invalid analysis media endpoint"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("invalid analysis media endpoint");
    }
    Ok(url)
}

pub(super) fn acquired_root(api: Option<String>, music: Option<String>) -> Result<Option<PathBuf>> {
    if matches!((&api, &music), (Some(a), Some(b)) if Path::new(a) != Path::new(b)) {
        bail!("MUSIC_DIR and MINT_API_ACQUIRED_DIR must select the same acquired root");
    }
    Ok(api.or(music).map(PathBuf::from))
}

impl Options {
    fn new(values: Values) -> Result<Self> {
        let media = media_url(&values.media)?;
        let parallel = concurrency(values.concurrency.as_deref())?;
        let force_remote_only = remote_only(values.remote_only.as_deref())?;
        let scratch = values.cache.unwrap_or_else(|| PathBuf::from("/work"));
        let ffmpeg = values
            .ffmpeg
            .unwrap_or_else(|| PathBuf::from("/usr/bin/ffmpeg"));
        let ffprobe = values
            .ffprobe
            .unwrap_or_else(|| PathBuf::from("/usr/bin/ffprobe"));
        let roots = MediaRoots::new(&values.indexed, values.acquired.as_deref())?;
        scratch_directory(&scratch, &values.indexed, values.acquired.as_deref())?;
        executable(&ffmpeg, "FFMPEG_PATH")?;
        executable(&ffprobe, "FFPROBE_PATH")?;
        // A missing or invalid model pack degrades to DSP-only analysis.
        let models =
            values
                .models
                .as_deref()
                .and_then(|dir| match analysis_worker::load_models(dir) {
                    Ok(models) => Some(models),
                    Err(error) => {
                        eprintln!("MINT_MODELS_DIR ignored: {error}");
                        None
                    }
                });

        Ok(Self {
            database: values.database,
            media,
            scratch,
            worker: WorkerConfig {
                roots,
                tools: DecoderTools { ffmpeg, ffprobe },
                limits: DecoderLimits {
                    max_input_bytes: MAX_ORIGINAL_BYTES,
                    max_pcm_bytes: 2 * 1024 * 1024 * 1024,
                    max_probe_bytes: 1024 * 1024,
                    max_stderr_bytes: 16 * 1024 * 1024,
                    max_duration: Duration::from_secs(3600),
                    timeout: Duration::from_secs(300),
                },
                max_parallel: parallel,
                force_remote_only,
                models,
            },
        })
    }

    pub(crate) fn from_env(database: String) -> Result<Self> {
        Self::new(Values {
            database,
            media: super::required("MEDIA_GRPC_URL")?,
            indexed: PathBuf::from(super::required("EXISTING_MUSIC_DIR")?),
            acquired: acquired_root(
                super::optional("MINT_API_ACQUIRED_DIR")?,
                super::optional("MUSIC_DIR")?,
            )?,
            cache: super::optional("ANALYSIS_CACHE_DIR")?.map(PathBuf::from),
            ffmpeg: super::optional("FFMPEG_PATH")?.map(PathBuf::from),
            ffprobe: super::optional("FFPROBE_PATH")?.map(PathBuf::from),
            concurrency: super::optional("ANALYSIS_CONCURRENCY")?,
            remote_only: super::optional("ANALYSIS_REMOTE_ONLY")?,
            models: super::optional("MINT_MODELS_DIR")?.map(PathBuf::from),
        })
    }
}

pub(crate) async fn run(options: Options, stop: watch::Receiver<bool>) -> Result<()> {
    let database = PgConnectOptions::from_str(&options.database)
        .map_err(|_| anyhow!("invalid analysis database configuration"))?
        .disable_statement_logging();
    let connect = async {
        timeout(
            CONNECT_TIMEOUT,
            PgPoolOptions::new()
                .max_connections(options.worker.max_parallel as u32 + 2)
                .acquire_timeout(CONNECT_TIMEOUT)
                .connect_with(database),
        )
        .await
        .map_err(|_| anyhow!("analysis database connection timed out"))?
        .map_err(|_| anyhow!("analysis database connection failed"))
    };
    let pool = tokio::select! {
        biased;
        _ = super::cancelled(stop.clone()) => return Ok(()),
        result = connect => result?,
    };
    let mut endpoint = Endpoint::from_shared(options.media.to_string())
        .map_err(|_| anyhow!("invalid analysis media endpoint"))?
        .connect_timeout(CONNECT_TIMEOUT);
    if options.media.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|_| anyhow!("invalid analysis media TLS configuration"))?;
    }
    let connect = async {
        timeout(CONNECT_TIMEOUT, endpoint.connect())
            .await
            .map_err(|_| anyhow!("analysis media connection timed out"))?
            .map_err(|_| anyhow!("analysis media connection failed"))
    };
    let channel = tokio::select! {
        biased;
        _ = super::cancelled(stop.clone()) => return Ok(()),
        result = connect => result?,
    };
    let media = AnalysisMedia::new(
        AnalysisMediaClient::new(channel),
        &options.scratch,
        MAX_ORIGINAL_BYTES,
        options.worker.max_parallel,
    )?;
    let mut worker = tokio::select! {
        biased;
        _ = super::cancelled(stop.clone()) => return Ok(()),
        result = analysis_worker::start(pool, media, options.worker) => result?,
    };
    tokio::select! {
        result = worker.wait() => {
            result?;
            bail!("analysis scheduler exited unexpectedly")
        }
        _ = super::cancelled(stop) => {
            worker.shutdown().await?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{symlink, DirBuilderExt, PermissionsExt},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
                "analysis-config-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            for name in ["indexed", "acquired", "scratch"] {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(path.join(name))
                    .unwrap();
            }
            Self(path)
        }

        fn values(&self) -> Values {
            let executable = std::env::current_exe().unwrap();
            Values {
                database: "postgres://fixture@localhost/mint".to_owned(),
                media: "https://media.example.invalid".to_owned(),
                indexed: self.0.join("indexed"),
                acquired: Some(self.0.join("acquired")),
                cache: Some(self.0.join("scratch")),
                ffmpeg: Some(executable.clone()),
                ffprobe: Some(executable),
                concurrency: None,
                remote_only: None,
                models: None,
            }
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn concurrency_and_remote_only_are_strict() {
        assert_eq!(concurrency(None).unwrap(), 1);
        for value in ["1", "2", "3", "4"] {
            assert_eq!(concurrency(Some(value)).unwrap().to_string(), value);
        }
        for value in ["", "0", "5", "-1", "2.0", " 2", "999999999999999999999"] {
            assert!(concurrency(Some(value)).is_err(), "{value:?}");
        }
        assert!(!remote_only(None).unwrap());
        assert!(!remote_only(Some("false")).unwrap());
        assert!(remote_only(Some("true")).unwrap());
        for value in ["", "TRUE", "0", "false "] {
            assert!(remote_only(Some(value)).is_err(), "{value:?}");
        }
    }

    #[test]
    fn acquired_root_configuration_must_agree() {
        assert_eq!(
            acquired_root(None, Some("/music".into())).unwrap(),
            Some(PathBuf::from("/music"))
        );
        assert_eq!(
            acquired_root(Some("/music".into()), Some("/music".into())).unwrap(),
            Some(PathBuf::from("/music"))
        );
        assert!(acquired_root(Some("/one".into()), Some("/two".into())).is_err());
    }

    #[test]
    fn media_endpoint_is_private_and_sanitized() {
        assert!(media_url("http://127.0.0.1:50051").is_ok());
        assert!(media_url("https://media.example.invalid:443").is_ok());
        for value in [
            "ftp://media.example.invalid",
            "https://user:secret@media.example.invalid",
            "http://media.example.invalid/path",
            "http://media.example.invalid/?secret=yes",
            "http://media.example.invalid/#secret",
            "not a URL",
        ] {
            assert_eq!(
                media_url(value).unwrap_err().to_string(),
                "invalid analysis media endpoint"
            );
        }
    }

    #[test]
    fn scratch_and_roots_are_private_and_confined() {
        let dir = Directory::new();
        assert!(Options::new(dir.values()).is_ok());

        let mut values = dir.values();
        values.cache = Some(values.indexed.join("nested"));
        assert!(Options::new(values).is_err());
        let mut values = dir.values();
        values.acquired = Some(values.indexed.join("nested"));
        assert!(Options::new(values).is_err());
        let mut values = dir.values();
        values.cache = Some(PathBuf::from(format!("{}/scratch/", dir.0.display())));
        assert!(Options::new(values).is_err());
        let mut values = dir.values();
        values.cache = Some(PathBuf::from("relative"));
        assert!(Options::new(values).is_err());

        let scratch = dir.0.join("scratch");
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Options::new(dir.values()).is_err());
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).unwrap();

        let link = dir.0.join("link");
        symlink(&scratch, &link).unwrap();
        let mut values = dir.values();
        values.cache = Some(link);
        assert!(Options::new(values).is_err());
    }

    #[test]
    fn decoder_paths_must_be_absolute_and_executable() {
        let dir = Directory::new();
        let mut values = dir.values();
        values.ffmpeg = Some(PathBuf::from("ffmpeg"));
        assert!(Options::new(values).is_err());
        let not_executable = dir.0.join("not-executable");
        fs::write(&not_executable, b"fixture").unwrap();
        fs::set_permissions(&not_executable, fs::Permissions::from_mode(0o600)).unwrap();
        let mut values = dir.values();
        values.ffprobe = Some(not_executable);
        assert!(Options::new(values).is_err());
    }
}
