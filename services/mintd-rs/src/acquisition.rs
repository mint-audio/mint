use std::{net::Ipv4Addr, path::PathBuf, str::FromStr, time::Duration};

use anyhow::{anyhow, bail, Result};
use mint_pipeline_index::acquisition::{
    AudioLimits, AudioTools, Lidarr, Worker, WorkerConfig, Songs,
};
use mint_plugin::{download::MAX_BYTES, Local};
use sqlx::{postgres::PgConnectOptions, postgres::PgPoolOptions, ConnectOptions, PgPool};
use tokio::time::timeout;
use url::{Host, Url};

fn private_lidarr_url(value: &str) -> bool {
    let private_v4 = |ip: Ipv4Addr| ip.is_private() || ip.is_loopback();
    Url::parse(value).ok().is_some_and(|url| match url.host() {
        Some(Host::Ipv4(ip)) => private_v4(ip),
        Some(Host::Ipv6(ip)) => ip
            .to_ipv4_mapped()
            .map(private_v4)
            .unwrap_or_else(|| ip.is_loopback() || ip.is_unique_local()),
        _ => false,
    })
}

pub(super) struct Options {
    database: String,
    worker: Worker,
}

impl Options {
    pub(super) fn from_env(
        database: String,
        redis: String,
        api_on: bool,
        plugins: &Local,
    ) -> Result<Self> {
        let mut source = super::required("MINT_ACQUISITION_SOURCE")?;
        if !matches!(source.as_str(), "lidarr" | "native" | "cobalt")
            || super::required("MINT_ACQUISITION_AUTHORIZED")? != "true"
        {
            bail!("acquisition requires an explicitly authorized lidarr or native source");
        }
        if source == "cobalt" {
            eprintln!(
                "MINT_ACQUISITION_SOURCE=cobalt is the old name of native."
            );
            source = "native".into();
        }
        let api_root = super::optional("MINT_API_ACQUIRED_DIR")?;
        if api_on && api_root.is_none() {
            bail!("acquisition with the API requires MINT_API_ACQUIRED_DIR");
        }

        let acquired_root =
            super::analysis::acquired_root(api_root, Some(super::required("MUSIC_DIR")?))?
                .ok_or_else(|| anyhow!("acquisition requires an acquired root"))?;
        let original_root = PathBuf::from(super::required("EXISTING_MUSIC_DIR")?);
        let tools = AudioTools {
            ffmpeg: PathBuf::from(
                super::optional("FFMPEG_PATH")?.unwrap_or_else(|| "/usr/bin/ffmpeg".into()),
            ),
            ffprobe: PathBuf::from(
                super::optional("FFPROBE_PATH")?.unwrap_or_else(|| "/usr/bin/ffprobe".into()),
            ),
        };
        super::analysis::executable(&tools.ffmpeg, "FFMPEG_PATH")?;
        super::analysis::executable(&tools.ffprobe, "FFPROBE_PATH")?;
        let (lidarr, songs) = if source == "lidarr" {
            let url = super::required("MINT_ACQUISITION_LIDARR_URL")?;
            let key = super::required("MINT_ACQUISITION_LIDARR_API_KEY")?;
            if !private_lidarr_url(&url) {
                bail!("invalid authorized Lidarr configuration");
            }
            let source_root = PathBuf::from(super::required("MINT_ACQUISITION_LIDARR_ROOT")?);
            (
                Some(
                    Lidarr::new(&url, &key, source_root)
                        .map_err(|_| anyhow!("invalid authorized Lidarr configuration"))?,
                ),
                None,
            )
        } else {
            let scratch = match super::optional("MINT_ACQUISITION_SCRATCH_DIR")? {
                Some(scratch) => scratch,
                None => {
                    let legacy = super::optional("MINT_ACQUISITION_COBALT_ROOT")?
                        .ok_or_else(|| anyhow!("MINT_ACQUISITION_SCRATCH_DIR is required"))?;
                    eprintln!("MINT_ACQUISITION_COBALT_ROOT is deprecated; set MINT_ACQUISITION_SCRATCH_DIR.");
                    legacy
                }
            };
            let scratch = PathBuf::from(scratch);
            if scratch.starts_with(&acquired_root)
                || acquired_root.starts_with(&scratch)
                || scratch.starts_with(&original_root)
                || original_root.starts_with(&scratch)
            {
                bail!("acquisition scratch must be separate from acquired and original media");
            }
            if let (true, Some(downloader)) = (api_on, plugins.downloader()) {
                mint_native_api::song_admin::allow_previews(downloader);
            }
            (
                None,
                Some(
                    Songs::new(plugins, scratch)
                        .map_err(|_| anyhow!("invalid acquisition scratch directory"))?,
                ),
            )
        };
        let worker = Worker::new(WorkerConfig {
            lidarr,
            songs,
            acquired_root,
            original_root: Some(original_root),
            tools,
            limits: AudioLimits {
                max_input_bytes: if source == "native" {
                    MAX_BYTES
                } else {
                    2 * 1024 * 1024 * 1024
                },
                max_pcm_bytes: 2 * 1024 * 1024 * 1024,
                max_probe_bytes: 1024 * 1024,
                max_stderr_bytes: 16 * 1024 * 1024,
                max_duration: Duration::from_secs(3600),
                timeout: Duration::from_secs(300),
            },
            max_attempts: 3,
            redis_url: Some(redis),
            require_library_index: true,
            catalog_url: super::optional("MINT_CATALOG_URL")?,
            music_videos: mint_pipeline_index::acquisition::videos::enabled(),
        })
        .map_err(|_| anyhow!("invalid acquisition worker configuration"))?;
        Ok(Self { database, worker })
    }

    pub(super) async fn connect(self) -> Result<(Worker, PgPool)> {
        let database = PgConnectOptions::from_str(&self.database)
            .map_err(|_| anyhow!("invalid acquisition database configuration"))?
            .disable_statement_logging();
        let pool = timeout(
            super::START_TIMEOUT,
            PgPoolOptions::new()
                // Six songs in hand, one listener for new requests and some headroom.
                .max_connections(10)
                .acquire_timeout(super::START_TIMEOUT)
                .connect_with(database),
        )
        .await
        .map_err(|_| anyhow!("acquisition database connection timed out"))?
        .map_err(|_| anyhow!("acquisition database connection failed"))?;
        Ok((self.worker, pool))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lidarr_endpoint_requires_private_literal_address() {
        for value in [
            "http://127.0.0.1:8686",
            "https://10.2.3.4",
            "http://172.16.0.1",
            "http://192.168.1.2",
            "http://[::1]:8686",
            "http://[fd00::1]",
            "http://[::ffff:10.1.2.3]",
        ] {
            assert!(private_lidarr_url(value), "{value}");
        }
        for value in [
            "http://example.test",
            "http://localhost",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "http://[2001:4860:4860::8888]",
            "http://[::ffff:8.8.8.8]",
            "invalid",
        ] {
            assert!(!private_lidarr_url(value), "{value}");
        }
    }
}
