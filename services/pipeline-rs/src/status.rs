use anyhow::{bail, Context, Result};
use redis::{aio::MultiplexedConnection, AsyncConnectionConfig};
use serde_json::json;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::timeout;
use url::Url;

const REDIS_TIMEOUT: Duration = Duration::from_secs(5);
const LOCK: &str = "mint:library-index:lock";
const LOCK_TTL_MS: u32 = 120_000;
const REPORT: &str = "if redis.call('get', KEYS[1]) == ARGV[1] then redis.call('set', KEYS[2], ARGV[2]); return 1 else return 0 end";
const COMPLETE: &str = "if redis.call('get', KEYS[1]) == ARGV[1] then redis.call('del', KEYS[3]); redis.call('set', KEYS[2], ARGV[2]); return 1 else return 0 end";
const RENEW: &str = "if redis.call('get', KEYS[1]) == ARGV[1] then return redis.call('pexpire', KEYS[1], ARGV[2]) else return 0 end";
const RELEASE: &str = "if redis.call('get', KEYS[1]) == ARGV[1] then return redis.call('del', KEYS[1]) else return 0 end";

pub struct Status {
    connection: MultiplexedConnection,
    token: Option<String>,
    renewal: Option<tokio::task::JoinHandle<()>>,
    lost: Arc<AtomicBool>,
}
impl Drop for Status {
    fn drop(&mut self) {
        if let Some(task) = self.renewal.take() {
            task.abort();
        }
    }
}
fn timestamp() -> Result<String> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::gmtime_r(&seconds, &mut tm) }.is_null() {
        bail!("Clock unavailable");
    }
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    ))
}
fn validate_url(value: &str) -> Result<()> {
    let url = Url::parse(value).context("Invalid Redis configuration")?;
    if !matches!(url.scheme(), "redis" | "rediss")
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || (!url.username().is_empty() && url.password().is_none())
    {
        bail!("Unsupported Redis configuration");
    }
    let db = url.path().strip_prefix('/').unwrap_or(url.path());
    if !db.bytes().all(|c| c.is_ascii_digit()) || (!db.is_empty() && db.parse::<u32>().is_err()) {
        bail!("Invalid Redis database");
    }
    Ok(())
}
impl Status {
    pub async fn connect(value: &str) -> Result<Self> {
        validate_url(value)?;
        let client = redis::Client::open(value)?;
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(REDIS_TIMEOUT))
            .set_response_timeout(Some(REDIS_TIMEOUT));
        let connection = timeout(
            REDIS_TIMEOUT,
            client.get_multiplexed_async_connection_with_config(&config),
        )
        .await??;
        Ok(Self {
            connection,
            token: None,
            renewal: None,
            lost: Arc::new(AtomicBool::new(false)),
        })
    }
    pub async fn bind_lease(&mut self, inherited: Option<&str>) -> Result<()> {
        if let Some(token) = inherited {
            if token.is_empty()
                || token.len() > 128
                || !token
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                bail!("Invalid library lease");
            }
            self.token = Some(token.to_owned());
            return self.verify_owner().await;
        }
        let mut bytes = [0u8; 32];
        let mut read = 0;
        while read < bytes.len() {
            let n = unsafe {
                libc::getrandom(bytes[read..].as_mut_ptr().cast(), bytes.len() - read, 0)
            };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                bail!("Cannot generate library lease");
            }
            if n == 0 {
                bail!("Cannot generate library lease");
            }
            read += n as usize;
        }
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let acquired: Option<String> = timeout(
            REDIS_TIMEOUT,
            redis::cmd("SET")
                .arg(LOCK)
                .arg(&token)
                .arg("PX")
                .arg(LOCK_TTL_MS)
                .arg("NX")
                .query_async(&mut self.connection),
        )
        .await??;
        if acquired.as_deref() != Some("OK") {
            return Err(crate::LeaseContended.into());
        }
        self.token = Some(token.clone());
        let mut connection = self.connection.clone();
        let lost = self.lost.clone();
        self.renewal = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let result = timeout(
                    REDIS_TIMEOUT,
                    redis::cmd("EVAL")
                        .arg(RENEW)
                        .arg(1)
                        .arg(LOCK)
                        .arg(&token)
                        .arg(LOCK_TTL_MS)
                        .query_async::<i64>(&mut connection),
                )
                .await;
                if !matches!(result, Ok(Ok(1))) {
                    lost.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }));
        Ok(())
    }
    pub async fn verify_owner(&mut self) -> Result<()> {
        if self.lost.load(Ordering::SeqCst) {
            bail!("Library indexing lease lost");
        }
        let token = self.token.as_ref().context("Library lease unavailable")?;
        let owner: Option<String> = timeout(
            REDIS_TIMEOUT,
            redis::cmd("GET")
                .arg(LOCK)
                .query_async(&mut self.connection),
        )
        .await??;
        if owner.as_ref() != Some(token) {
            self.lost.store(true, Ordering::SeqCst);
            bail!("Library indexing lease lost");
        }
        Ok(())
    }
    pub async fn release(&mut self) {
        if let Some(task) = self.renewal.take() {
            task.abort();
            let _ = task.await;
            if let Some(token) = &self.token {
                let _ = timeout(
                    REDIS_TIMEOUT,
                    redis::cmd("EVAL")
                        .arg(RELEASE)
                        .arg(1)
                        .arg(LOCK)
                        .arg(token)
                        .query_async::<i64>(&mut self.connection),
                )
                .await;
            }
        }
    }
    pub async fn report(
        &mut self,
        state: &str,
        indexed: usize,
        message: Option<&str>,
    ) -> Result<()> {
        if state != "error" && self.lost.load(Ordering::SeqCst) {
            bail!("Library indexing lease lost");
        }
        let mut value =
            json!({"state":state,"indexed":indexed,"skipped":0,"checkedAt":timestamp()?});
        if let Some(message) = message {
            value["message"] = json!(message);
        }
        if timeout(
            REDIS_TIMEOUT,
            redis::cmd("EVAL")
                .arg(REPORT)
                .arg(2)
                .arg(LOCK)
                .arg("mint:library-index")
                .arg(self.token.as_ref().context("Library lease unavailable")?)
                .arg(value.to_string())
                .query_async::<i64>(&mut self.connection),
        )
        .await??
            == 1
        {
            Ok(())
        } else {
            bail!("Library indexing lease lost")
        }
    }
    pub async fn complete(&mut self, indexed: usize) -> Result<()> {
        if self.lost.load(Ordering::SeqCst) {
            bail!("Library indexing lease lost");
        }
        let value = json!({"state":"ready","indexed":indexed,"skipped":0,"checkedAt":timestamp()?});
        if timeout(
            REDIS_TIMEOUT,
            redis::cmd("EVAL")
                .arg(COMPLETE)
                .arg(3)
                .arg(LOCK)
                .arg("mint:library-index")
                .arg("mint:stats")
                .arg(self.token.as_ref().context("Library lease unavailable")?)
                .arg(value.to_string())
                .query_async::<i64>(&mut self.connection),
        )
        .await??
            == 1
        {
            Ok(())
        } else {
            bail!("Library indexing lease lost")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_supported_urls_and_rejects_unsupported_options() {
        for url in [
            "redis://127.0.0.1",
            "redis://:password@localhost:6379/2",
            "rediss://user:password@localhost/4",
        ] {
            assert!(validate_url(url).is_ok(), "{url}");
        }
        for url in [
            "https://localhost",
            "redis://user@localhost",
            "rediss://localhost/1?insecure=true",
            "redis://localhost/#insecure",
            "redis://localhost/1/2",
            "redis://localhost/nope",
            "redis://localhost/4294967296",
        ] {
            assert!(validate_url(url).is_err(), "{url}");
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use std::{
        path::PathBuf,
        process::{Child, Command, Stdio},
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

    async fn failure_server(mode: &str) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mode = mode.to_owned();
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio::io::BufReader::new(socket);
            loop {
                let mut line = String::new();
                if socket.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let count = line
                    .trim()
                    .trim_start_matches('*')
                    .parse::<usize>()
                    .unwrap();
                let mut args = Vec::new();
                for _ in 0..count {
                    line.clear();
                    socket.read_line(&mut line).await.unwrap();
                    let len = line
                        .trim()
                        .trim_start_matches('$')
                        .parse::<usize>()
                        .unwrap();
                    let mut data = vec![0; len + 2];
                    socket.read_exact(&mut data).await.unwrap();
                    args.push(String::from_utf8_lossy(&data[..len]).to_string());
                }
                if args[0] == "EVAL" && mode == "stall" {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    break;
                }
                let reply: &[u8] = if args[0] == "EVAL" {
                    if mode == "malformed" {
                        b"!invalid\r\n"
                    } else {
                        b"-ERR denied\r\n"
                    }
                } else {
                    b"+OK\r\n"
                };
                if socket.get_mut().write_all(reply).await.is_err() {
                    break;
                }
            }
        });
        (address, task)
    }

    #[tokio::test]
    async fn command_error_is_not_treated_as_success() {
        let (address, task) = failure_server("error").await;
        let mut status = Status::connect(&format!("redis://{address}"))
            .await
            .unwrap();
        status.token = Some("fixture".to_owned());
        assert!(status.report("indexing", 0, None).await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn renewal_failure_prevents_progress_and_ready() {
        let (address, task) = failure_server("error").await;
        let mut status = Status::connect(&format!("redis://{address}"))
            .await
            .unwrap();
        status.token = Some("fixture".to_owned());
        status.lost.store(true, Ordering::SeqCst);
        assert!(status.report("indexing", 0, None).await.is_err());
        assert!(status.complete(0).await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn malformed_response_fails_closed() {
        let (address, task) = failure_server("malformed").await;
        let mut status = Status::connect(&format!("redis://{address}"))
            .await
            .unwrap();
        status.token = Some("fixture".to_owned());
        assert!(status.report("indexing", 0, None).await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn command_timeout_fails_closed() {
        let (address, task) = failure_server("stall").await;
        let mut status = Status::connect(&format!("redis://{address}"))
            .await
            .unwrap();
        status.token = Some("fixture".to_owned());
        let result = timeout(Duration::from_secs(7), status.report("indexing", 0, None)).await;
        assert!(result.expect("command exceeded timeout").is_err());
        task.abort();
    }

    struct Fixture {
        dir: PathBuf,
        child: Option<Child>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Some(child) = &mut self.child {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn listeners_ready(plain_port: u16, tls_port: u16) -> bool {
        let (plain, tls) = tokio::join!(
            tokio::net::TcpStream::connect(("127.0.0.1", plain_port)),
            tokio::net::TcpStream::connect(("127.0.0.1", tls_port)),
        );
        plain.is_ok() && tls.is_ok()
    }

    #[tokio::test]
    async fn readiness_requires_both_redis_listeners() -> Result<()> {
        let plain = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let tls = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let plain_port = plain.local_addr()?.port();
        let tls_port = tls.local_addr()?.port();
        assert!(listeners_ready(plain_port, tls_port).await);
        let unavailable = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let unavailable_port = unavailable.local_addr()?.port();
        drop(unavailable);
        assert!(!listeners_ready(plain_port, unavailable_port).await);
        assert!(!listeners_ready(unavailable_port, tls_port).await);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires task-owned Redis binary and openssl"]
    async fn real_redis_auth_database_and_tls() -> Result<()> {
        let binary = std::env::var("PIPELINE_TEST_REDIS_BINARY")
            .context("set PIPELINE_TEST_REDIS_BINARY")?;
        let dir = std::env::current_dir()?.join(format!(
            ".redis-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        std::fs::create_dir(&dir)?;
        let mut fixture = Fixture {
            dir: dir.clone(),
            child: None,
        };
        let cert = dir.join("cert.pem");
        let key = dir.join("key.pem");
        let output = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-addext",
                "subjectAltName=DNS:localhost",
                "-addext",
                "basicConstraints=critical,CA:FALSE",
                "-keyout",
            ])
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .output()?;
        if !output.status.success() {
            bail!("Cannot generate Redis fixture certificate");
        }
        let plain = std::net::TcpListener::bind("127.0.0.1:0")?;
        let tls = std::net::TcpListener::bind("127.0.0.1:0")?;
        let plain_port = plain.local_addr()?.port();
        let tls_port = tls.local_addr()?.port();
        drop(plain);
        drop(tls);
        let mut command = Command::new(binary);
        command
            .args([
                "--bind",
                "127.0.0.1",
                "--port",
                &plain_port.to_string(),
                "--tls-port",
                &tls_port.to_string(),
                "--tls-auth-clients",
                "no",
                "--save",
                "",
                "--appendonly",
                "no",
                "--requirepass",
                "fixture-pass+word",
                "--dir",
            ])
            .arg(&dir)
            .arg("--tls-cert-file")
            .arg(&cert)
            .arg("--tls-key-file")
            .arg(&key)
            .arg("--tls-ca-cert-file")
            .arg(&cert)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(path) = std::env::var("PIPELINE_TEST_REDIS_LIB_DIR") {
            command.env("LD_LIBRARY_PATH", path);
        }
        fixture.child = Some(command.spawn()?);
        timeout(Duration::from_secs(15), async {
            loop {
                if fixture.child.as_mut().unwrap().try_wait()?.is_some() {
                    bail!("Redis exited before readiness");
                }
                if listeners_ready(plain_port, tls_port).await {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .context("Timed out waiting for Redis listeners")??;
        let plain_url = format!("redis://default:fixture-pass%2Bword@127.0.0.1:{plain_port}/3");
        let zero_url = format!("redis://:fixture-pass%2Bword@127.0.0.1:{plain_port}/0");
        let mut status = Status::connect(&plain_url).await?;
        status.bind_lease(None).await?;
        let mut db3 = redis::Client::open(plain_url.as_str())?
            .get_multiplexed_async_connection()
            .await?;
        let mut db0 = redis::Client::open(zero_url.as_str())?
            .get_multiplexed_async_connection()
            .await?;
        redis::cmd("SET")
            .arg("mint:stats")
            .arg("fixture")
            .query_async::<()>(&mut db3)
            .await?;
        redis::cmd("SET")
            .arg("mint:stats")
            .arg("other-db")
            .query_async::<()>(&mut db0)
            .await?;
        status.report("indexing", 17, None).await?;
        let text: String = redis::cmd("GET")
            .arg("mint:library-index")
            .query_async(&mut db3)
            .await?;
        let value: serde_json::Value = serde_json::from_str(&text)?;
        assert_eq!(value["state"], "indexing");
        assert_eq!(value["indexed"], 17);
        assert!(value["checkedAt"].as_str().unwrap().ends_with('Z'));
        status.complete(17).await?;
        assert_eq!(
            redis::cmd("GET")
                .arg("mint:stats")
                .query_async::<Option<String>>(&mut db3)
                .await?,
            None
        );
        assert_eq!(
            redis::cmd("GET")
                .arg("mint:stats")
                .query_async::<String>(&mut db0)
                .await?,
            "other-db"
        );
        let mut overlap = Status::connect(&plain_url).await?;
        assert!(overlap.bind_lease(None).await.is_err());
        redis::cmd("SET")
            .arg(LOCK)
            .arg("next-owner")
            .arg("PX")
            .arg(30_000)
            .query_async::<()>(&mut db3)
            .await?;
        redis::cmd("SET")
            .arg("mint:stats")
            .arg("next-stats")
            .query_async::<()>(&mut db3)
            .await?;
        assert!(status.report("ready", 999, None).await.is_err());
        assert!(status.complete(999).await.is_err());
        assert!(status.verify_owner().await.is_err());
        status.release().await;
        assert_eq!(
            redis::cmd("GET")
                .arg(LOCK)
                .query_async::<String>(&mut db3)
                .await?,
            "next-owner"
        );
        assert_eq!(
            redis::cmd("GET")
                .arg("mint:stats")
                .query_async::<String>(&mut db3)
                .await?,
            "next-stats"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(
                &redis::cmd("GET")
                    .arg("mint:library-index")
                    .query_async::<String>(&mut db3)
                    .await?
            )?["indexed"],
            17
        );
        redis::cmd("DEL")
            .arg(LOCK)
            .query_async::<i64>(&mut db3)
            .await?;
        assert!(
            Status::connect(&format!("redis://:wrong@127.0.0.1:{plain_port}/3"))
                .await
                .is_err()
        );
        let tls_url = format!("rediss://:fixture-pass%2Bword@localhost:{tls_port}/3");
        for (trust, should_succeed) in [(&cert, "yes"), (&dir.join("missing.pem"), "no")] {
            let output = tokio::task::spawn_blocking({
                let tls_url = tls_url.clone();
                let trust = trust.to_owned();
                move || {
                    Command::new(std::env::current_exe().unwrap())
                        .args([
                            "--exact",
                            "status::integration_tests::tls_child",
                            "--ignored",
                        ])
                        .env("PIPELINE_TEST_TLS_URL", tls_url)
                        .env("PIPELINE_TEST_TLS_EXPECT", should_succeed)
                        .env("SSL_CERT_FILE", trust)
                        .output()
                }
            })
            .await??;
            if !output.status.success() {
                bail!(
                    "TLS fixture child failed: {}",
                    String::from_utf8_lossy(&output.stdout)
                );
            }
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
        let tls_result: String = redis::cmd("GET")
            .arg("mint:library-index")
            .query_async(&mut db3)
            .await?;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&tls_result)?["indexed"],
            7
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "helper for TLS subprocess"]
    async fn tls_child() -> Result<()> {
        let Ok(url) = std::env::var("PIPELINE_TEST_TLS_URL") else {
            return Ok(());
        };
        let expected = std::env::var("PIPELINE_TEST_TLS_EXPECT")?;
        let result = Status::connect(&url).await;
        if expected == "yes" {
            let mut status = result.context("TLS connection failed")?;
            status.bind_lease(None).await?;
            status.complete(7).await?;
            status.release().await;
        } else {
            assert!(result.is_err());
        }
        Ok(())
    }
}
