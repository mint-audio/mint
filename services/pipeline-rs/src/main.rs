use std::{future::Future, path::Path, time::Duration};
use tokio::sync::watch;

const DEFAULT_INTERVAL: u64 = 6 * 60 * 60;

fn interval(value: Option<&str>) -> Result<Duration, ()> {
    let seconds = match value {
        None => DEFAULT_INTERVAL,
        Some(value) if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
            value.parse().map_err(|_| ())?
        }
        Some(_) => return Err(()),
    };
    if !(1..=DEFAULT_INTERVAL).contains(&seconds) {
        return Err(());
    }
    Ok(Duration::from_secs(seconds))
}

async fn schedule<F, Run, Stop>(interval: Duration, mut scan: F, stop: Stop) -> anyhow::Result<()>
where
    F: FnMut(watch::Receiver<bool>) -> Run,
    Run: Future<Output = anyhow::Result<mint_pipeline_index::ScanOutcome>>,
    Stop: Future<Output = ()>,
{
    tokio::pin!(stop);
    let (cancel, receiver) = watch::channel(false);
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => return Ok(()),
            _ = std::future::ready(()) => {}
        }
        let run = scan(receiver.clone());
        tokio::pin!(run);
        let (result, stopping) = tokio::select! {
            biased;
            _ = &mut stop => (None, true),
            result = &mut run => (Some(result), false),
        };
        // Request cancellation, then drain the scan and its lease cleanup.
        let result = match result {
            Some(result) => result,
            None => {
                let _ = cancel.send(true);
                run.await
            }
        };
        match result {
            Ok(mint_pipeline_index::ScanOutcome::Complete(count)) => {
                println!("Library scan completed: {count} files indexed.")
            }
            Ok(mint_pipeline_index::ScanOutcome::Cancelled(count)) => {
                println!("Library scan cancelled after {count} files; scan is incomplete.");
            }
            Err(error) if error.is::<mint_pipeline_index::LeaseContended>() => {
                eprintln!("Library scan skipped: another scanner holds the lease.");
            }
            Err(_) => {
                eprintln!("Library indexing failed; scan may be incomplete. Check the service, mount, database and Redis configuration.");
                return Err(anyhow::anyhow!("Library indexing failed"));
            }
        }
        if stopping {
            return Ok(());
        }
        tokio::select! {
            biased;
            _ = &mut stop => return Ok(()),
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

#[tokio::main]
async fn main() {
    let command = std::env::args().nth(1);
    if !matches!(command.as_deref(), Some("index" | "serve")) {
        eprintln!("Usage: mint-pipeline-index index|serve (requires DATABASE_URL, REDIS_URL, MEDIA_GRPC_URL, EXISTING_MUSIC_DIR)");
        std::process::exit(2);
    }
    let settings = (
        std::env::var("DATABASE_URL"),
        std::env::var("REDIS_URL"),
        std::env::var("MEDIA_GRPC_URL"),
        std::env::var("EXISTING_MUSIC_DIR"),
    );
    let (Ok(database), Ok(redis), Ok(media), Ok(root)) = settings else {
        eprintln!("Missing required indexing configuration; no scan was started.");
        std::process::exit(2);
    };
    if command.as_deref() == Some("index") {
        match mint_pipeline_index::index(&database, &redis, &media, Path::new(&root)).await {
            Ok(count) => println!("Library scan completed: {count} files indexed."),
            Err(_) => {
                eprintln!("Library indexing failed; scan may be incomplete. Check the service, mount, database and Redis configuration.");
                std::process::exit(1);
            }
        }
        return;
    }

    // A long-lived service must acquire and renew its own lease on every scan.
    if std::env::var_os("MINT_PIPELINE_INDEX_LEASE_TOKEN").is_some() {
        eprintln!("Inherited library leases are not supported by serve.");
        std::process::exit(2);
    }
    let configured = std::env::var("MINT_PIPELINE_INDEX_INTERVAL_SECONDS");
    let interval = match configured {
        Ok(value) => interval(Some(&value)),
        Err(std::env::VarError::NotPresent) => interval(None),
        Err(_) => Err(()),
    };
    let Ok(interval) = interval else {
        eprintln!("Invalid scan interval; expected whole seconds between 1 and 21600.");
        std::process::exit(2);
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .unwrap_or_else(|_| {
            eprintln!("Cannot install shutdown handler.");
            std::process::exit(1);
        });
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .unwrap_or_else(|_| {
            eprintln!("Cannot install shutdown handler.");
            std::process::exit(1);
        });
    let stop = async {
        tokio::select! {
            _ = term.recv() => {},
            _ = interrupt.recv() => {},
        }
    };
    if schedule(
        interval,
        |stop| {
            mint_pipeline_index::index_cancellable(
                &database,
                &redis,
                &media,
                Path::new(&root),
                None,
                stop,
            )
        },
        stop,
    )
    .await
    .is_err()
    {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::sync::{mpsc, oneshot};

    #[test]
    fn validates_interval() {
        assert_eq!(interval(None), Ok(Duration::from_secs(21600)));
        assert_eq!(interval(Some("1")), Ok(Duration::from_secs(1)));
        assert_eq!(interval(Some("21600")), Ok(Duration::from_secs(21600)));
        for value in [
            "",
            "0",
            "21601",
            "-1",
            "1.5",
            " 1",
            "999999999999999999999999",
        ] {
            assert!(interval(Some(value)).is_err());
        }
    }

    #[tokio::test]
    async fn starts_immediately_waits_after_completion_and_drains_on_shutdown() {
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let (complete_tx, complete_rx) = mpsc::unbounded_channel::<()>();
        let complete_rx = Arc::new(tokio::sync::Mutex::new(complete_rx));
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let task = tokio::spawn(async move {
            schedule(
                Duration::from_millis(100),
                |_stop| {
                    let started_tx = started_tx.clone();
                    let rx = complete_rx.clone();
                    calls.fetch_add(1, Ordering::SeqCst);
                    started_tx.send(()).unwrap();
                    async move {
                        rx.lock().await.recv().await;
                        Ok(mint_pipeline_index::ScanOutcome::Complete(1))
                    }
                },
                async {
                    let _ = stop_rx.await;
                },
            )
            .await
        });
        started_rx.recv().await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        complete_tx.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), started_rx.recv())
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(1), started_rx.recv())
            .await
            .unwrap()
            .unwrap();
        stop_tx.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!task.is_finished());
        complete_tx.send(()).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn contention_retries_but_failure_exits() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let result = schedule(
            Duration::from_millis(20),
            move |_stop| {
                let n = count.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Err(mint_pipeline_index::LeaseContended.into())
                    } else {
                        Err(anyhow::anyhow!("private detail"))
                    }
                }
            },
            std::future::pending(),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn stop_is_forwarded_to_active_scan_and_idle_stop_is_prompt() {
        let (started_tx, started_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let mut started_tx = Some(started_tx);
        let task = tokio::spawn(async move {
            schedule(
                Duration::from_secs(60),
                move |mut cancelled| {
                    let started_tx = started_tx.take().unwrap();
                    async move {
                        started_tx.send(()).unwrap();
                        cancelled.wait_for(|value| *value).await.unwrap();
                        Ok(mint_pipeline_index::ScanOutcome::Cancelled(0))
                    }
                },
                async {
                    let _ = stop_rx.await;
                },
            )
            .await
        });
        started_rx.await.unwrap();
        stop_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        let (done_tx, done_rx) = oneshot::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let mut done_tx = Some(done_tx);
        let task = tokio::spawn(async move {
            schedule(
                Duration::from_secs(60),
                move |_| {
                    let done = done_tx.take().unwrap();
                    async move {
                        done.send(()).unwrap();
                        Ok(mint_pipeline_index::ScanOutcome::Complete(0))
                    }
                },
                async {
                    let _ = stop_rx.await;
                },
            )
            .await
        });
        done_rx.await.unwrap();
        stop_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
