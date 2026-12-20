use std::{
    future::Future,
    io,
    net::{AddrParseError, SocketAddr},
};

use mint_catalog_rs::{
    app_with_demand, serve_until, with_ytmusic_search, worker, music, AppState,
};

#[cfg(unix)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(not(unix))]
fn shutdown_signal() -> io::Result<impl Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

fn environment(name: &'static str) -> io::Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} must be valid Unicode"),
        )),
    }
}

fn listen_address(value: Option<&str>) -> Result<SocketAddr, AddrParseError> {
    value.unwrap_or("127.0.0.1:8098").parse()
}

fn demand_enabled(value: Option<&str>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("true") => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => Err("CATALOG_RS_DEMAND_ENABLED must be true or false"),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let contact = environment("MUSICBRAINZ_CONTACT")?;
    let database_url = environment("DATABASE_URL")?;
    let bridge_token = environment("CATALOG_BRIDGE_TOKEN")?;
    let demand_token = environment("CATALOG_DEMAND_TOKEN")?;
    let enabled =
        worker::worker_enabled(environment("CATALOG_MUSICBRAINZ_ARTIST_WORKER")?.as_deref())?;
    let demand_enabled = demand_enabled(environment("CATALOG_RS_DEMAND_ENABLED")?.as_deref())?;
    let ytmusic_search_enabled =
        music::enabled_setting(environment("CATALOG_RS_YTMUSIC_SEARCH_ENABLED")?.as_deref())?;
    if enabled && !worker::source_enabled(environment("MUSICBRAINZ_ENABLED")?.as_deref())? {
        return Err("The artist worker requires MUSICBRAINZ_ENABLED=true".into());
    }
    if demand_enabled && (!enabled || demand_token.is_none() || database_url.is_none()) {
        return Err(
            "Demand scheduling requires a demand token, database and enabled MusicBrainz worker"
                .into(),
        );
    }
    if demand_enabled
        && !environment("MUSICBRAINZ_ENABLED")?
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        return Err("Demand scheduling requires MUSICBRAINZ_ENABLED=true".into());
    }
    let state = AppState::new_with_database_and_bridge(
        contact.as_deref(),
        database_url.as_deref(),
        enabled,
    )?;
    let artist_worker = if enabled {
        Some(worker::ArtistWorker::new(
            &state,
            contact.as_deref(),
            worker::max_entities(environment("MAX_ENTITIES")?.as_deref())?,
            worker::request_interval(environment("SOURCE_INTERVAL_OVERRIDES")?.as_deref())?,
            environment("PUBLIC_SOURCES")?.as_deref(),
            environment("YTMUSIC_ENABLED")?.as_deref(),
        )?)
    } else {
        None
    };
    let app = app_with_demand(state, bridge_token, demand_token, demand_enabled)?;
    let cache_dir = music::cache_dir_setting(
        environment("CATALOG_RS_YTMUSIC_CACHE_DIR")?.as_deref(),
        environment("XDG_CACHE_HOME")?.as_deref(),
        environment("HOME")?.as_deref(),
    )?;
    let plugin = if ytmusic_search_enabled {
        mint_plugin::Local::from_env()
            .unwrap_or_else(|reason| {
                eprintln!("Music search is off: {reason}");
                Default::default()
            })
            .music()
    } else {
        None
    };
    let music = music::SearchAccess::new(plugin).with_cache_dir(cache_dir);
    if let Some(dir) = music.cache_dir() {
        eprintln!("Music page cache: {}", dir.display());
    }
    let app = with_ytmusic_search(app, music);
    let shutdown = shutdown_signal()?;
    let address = listen_address(environment("CATALOG_RS_LISTEN")?.as_deref())?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    eprintln!("mint-catalog-rs listening on {}", listener.local_addr()?);
    serve_until(listener, app, artist_worker, shutdown).await?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
        sync::mpsc,
        time::{Duration, Instant},
    };

    #[test]
    fn listen_address_is_private_by_default_and_configurable() {
        assert_eq!(
            listen_address(None).unwrap(),
            "127.0.0.1:8098".parse().unwrap()
        );
        assert_eq!(
            listen_address(Some("127.0.0.1:0")).unwrap(),
            "127.0.0.1:0".parse().unwrap()
        );
        assert!(listen_address(Some("not-an-address")).is_err());
    }

    #[test]
    fn demand_is_explicitly_opt_in() {
        assert_eq!(demand_enabled(None), Ok(false));
        assert_eq!(demand_enabled(Some("true")), Ok(true));
        assert_eq!(demand_enabled(Some("FALSE")), Ok(false));
        assert!(demand_enabled(Some("1")).is_err());
    }

    #[test]
    fn sigterm_requests_a_clean_shutdown() {
        const CHILD: &str = "MINT_CATALOG_RS_OWNED_SIGNAL_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let shutdown = shutdown_signal().unwrap();
                println!("signal-child-ready");
                io::stdout().flush().unwrap();
                shutdown.await;
            });
            return;
        }

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::sigterm_requests_a_clean_shutdown",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let (ready, receiver) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if line.contains("signal-child-ready") {
                    let _ = ready.send(());
                }
            }
        });
        if receiver.recv_timeout(Duration::from_secs(3)).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("owned signal test process did not become ready");
        }
        let sent = Command::new("/bin/kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        if !sent.success() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("could not signal owned test process");
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("owned signal test process failed to stop");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        reader.join().unwrap();
        assert!(status.success());
    }
}
