use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use redis::{AsyncCommands, TlsCertificates};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Files(PathBuf);
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn openssl(args: &[&str]) -> Result<()> {
    ensure!(
        Command::new("openssl")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success(),
        "openssl failed"
    );
    Ok(())
}
fn gateway(redis_url: &str, ca: Option<&Path>) -> Result<(ChildGuard, u16)> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mint-realtime"));
    command
        .env("REALTIME_RS_LISTEN", "127.0.0.1:0")
        .env("DATABASE_URL", "postgres://synthetic@127.0.0.1:1/synthetic")
        .env("REDIS_URL", redis_url)
        .env(
            "MINT_SIGNING_SECRET",
            "synthetic-signing-secret-for-testing-only",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(ca) = ca {
        command.env("REALTIME_RS_REDIS_CA_FILE", ca);
    } else {
        command.env_remove("REALTIME_RS_REDIS_CA_FILE");
    }
    let mut child = ChildGuard(command.spawn()?);
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().context("server stdout")?).read_line(&mut line)?;
    let addr: std::net::SocketAddr = line
        .trim()
        .strip_prefix("realtime listening on ")
        .context("missing server address")?
        .parse()?;
    Ok((child, addr.port()))
}
async fn health(port: u16) -> Result<bool> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    socket
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut data = Vec::new();
    socket.read_to_end(&mut data).await?;
    Ok(data.starts_with(b"HTTP/1.1 200"))
}
async fn wait_ready(port: u16) -> Result<()> {
    timeout(Duration::from_secs(8), async {
        loop {
            if health(port).await.unwrap_or(false) {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("TLS gateway did not become ready")?;
    Ok(())
}
#[tokio::test]
#[ignore = "requires explicitly supplied task-owned redis-server binary and openssl"]
async fn verified_tls_redis_gateway() -> Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let files = Files(
        std::env::current_dir()?.join(format!("realtime-tls-{}-{nonce}", std::process::id())),
    );
    std::fs::create_dir(&files.0)?;
    let ca = files.0.join("ca.pem");
    let cakey = files.0.join("ca.key");
    let key = files.0.join("server.key");
    let csr = files.0.join("server.csr");
    let cert = files.0.join("server.pem");
    let ext = files.0.join("ext.cnf");
    std::fs::write(&ext, "basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n")?;
    let ca_s = ca.to_str().context("CA path")?;
    let cakey_s = cakey.to_str().context("CA key path")?;
    let key_s = key.to_str().context("key path")?;
    let csr_s = csr.to_str().context("CSR path")?;
    let cert_s = cert.to_str().context("cert path")?;
    let ext_s = ext.to_str().context("ext path")?;
    openssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=Realtime Synthetic CA",
        "-keyout",
        cakey_s,
        "-out",
        ca_s,
    ])?;
    openssl(&[
        "req",
        "-new",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=synthetic",
        "-keyout",
        key_s,
        "-out",
        csr_s,
    ])?;
    openssl(&[
        "x509",
        "-req",
        "-in",
        csr_s,
        "-CA",
        ca_s,
        "-CAkey",
        cakey_s,
        "-CAcreateserial",
        "-days",
        "1",
        "-extfile",
        ext_s,
        "-out",
        cert_s,
    ])?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let _redis = ChildGuard(
        Command::new(std::env::var("REALTIME_TEST_REDIS_SERVER")?)
            .args([
                "--bind",
                "127.0.0.1",
                "--port",
                "0",
                "--tls-port",
                &port.to_string(),
                "--tls-cert-file",
                cert_s,
                "--tls-key-file",
                key_s,
                "--tls-ca-cert-file",
                ca_s,
                "--tls-auth-clients",
                "no",
                "--save",
                "",
                "--appendonly",
                "no",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let url = format!("rediss://127.0.0.1:{port}/");
    let root = std::fs::read(&ca)?;
    let client = redis::Client::build_with_tls(
        url.as_str(),
        TlsCertificates {
            client_tls: None,
            root_cert: Some(root),
        },
    )?;
    let mut redis = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Ok(c)) = timeout(
                Duration::from_millis(100),
                client.get_multiplexed_async_connection(),
            )
            .await
            {
                break c;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("TLS Redis failed to start")?;
    let (_untrusted, bad_port) = gateway(&url, None)?;
    sleep(Duration::from_millis(400)).await;
    ensure!(
        !health(bad_port).await?,
        "untrusted Redis certificate accepted"
    );
    TcpStream::connect(("localhost", port))
        .await
        .context("localhost does not reach test Redis")?;
    let (_wrong_name, wrong_port) = gateway(&format!("rediss://localhost:{port}/"), Some(&ca))?;
    sleep(Duration::from_millis(400)).await;
    ensure!(
        !health(wrong_port).await?,
        "Redis certificate hostname mismatch accepted"
    );
    let (_gateway, gateway_port) = gateway(&url, Some(&ca))?;
    wait_ready(gateway_port).await?;
    let (mut socket, _) = connect_async(format!("ws://127.0.0.1:{gateway_port}/ws")).await?;
    let hello = timeout(Duration::from_secs(3), socket.next())
        .await?
        .context("no hello")??;
    ensure!(matches!(hello, Message::Text(ref t) if t.contains("hello")));
    let _: () = redis
        .publish("mint:public", r#"{"type":"track","data":{}}"#)
        .await?;
    let event = timeout(Duration::from_secs(3), socket.next())
        .await?
        .context("no TLS pubsub event")??;
    ensure!(
        matches!(event, Message::Text(ref t) if t.contains("track")),
        "TLS event not delivered"
    );
    Ok(())
}
