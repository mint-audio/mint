use anyhow::{bail, Context, Result};
use bytes::BytesMut;
use redis::{
    aio::MultiplexedConnection, AsyncConnectionConfig, Client, ConnectionAddr, ProtocolVersion,
};
use rustls::{pki_types::ServerName, ClientConfig, RootCertStore};
use std::{io::Cursor, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    task::JoinHandle,
};
use tokio_rustls::TlsConnector;
use tokio_util::codec::Decoder;

// Includes protocol framing and channel bytes, not just the published payload.
const MAX_FRAME: usize = 70 * 1024;
trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}

pub struct Connection {
    pub conn: MultiplexedConnection,
    _tasks: ConnectionTasks,
}
struct ConnectionTasks(Vec<JoinHandle<()>>);
impl Drop for ConnectionTasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// Redis's maintained incremental parser is used as a gate: it sees at most MAX_FRAME
/// bytes per frame before the same complete frame is delivered to the client parser.
async fn gate<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut input: R,
    mut output: W,
) -> Result<()> {
    let mut codec = redis::ValueCodec::default();
    let mut parsing = BytesMut::new();
    let mut raw = BytesMut::new();
    let mut consumed = 0usize;
    let mut chunk = [0u8; 8192];
    loop {
        let count = input
            .read(&mut chunk[..(MAX_FRAME - raw.len()).min(8192)])
            .await?;
        if count == 0 {
            return Ok(());
        }
        raw.extend_from_slice(&chunk[..count]);
        parsing.extend_from_slice(&chunk[..count]);
        loop {
            let before = parsing.len();
            let frame = codec.decode(&mut parsing)?;
            consumed += before - parsing.len();
            if frame.is_none() {
                break;
            }
            output.write_all(&raw.split_to(consumed)).await?;
            consumed = 0;
        }
        if raw.len() >= MAX_FRAME {
            bail!("Redis response frame exceeds bound");
        }
    }
}

pub async fn connect(
    client: &Client,
    protocol: ProtocolVersion,
    ca: Option<&[u8]>,
    config: AsyncConnectionConfig,
) -> Result<Connection> {
    let info = client.get_connection_info();
    let stream: Box<dyn Transport> = match info.addr() {
        ConnectionAddr::Tcp(host, port) => {
            Box::new(TcpStream::connect((host.as_str(), *port)).await?)
        }
        ConnectionAddr::TcpTls {
            host,
            port,
            insecure,
            ..
        } => {
            if *insecure {
                bail!("insecure Redis TLS is not permitted");
            }
            let mut roots = RootCertStore::empty();
            if let Some(pem) = ca {
                let mut count = 0;
                for cert in rustls_pemfile::certs(&mut Cursor::new(pem)) {
                    roots.add(cert?)?;
                    count += 1;
                }
                if count == 0 {
                    bail!("Redis CA file contains no certificates");
                }
            } else {
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            }
            let tls = ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            let tcp = TcpStream::connect((host.as_str(), *port)).await?;
            let name = ServerName::try_from(host.clone()).context("invalid Redis TLS hostname")?;
            Box::new(TlsConnector::from(Arc::new(tls)).connect(name, tcp).await?)
        }
        #[cfg(unix)]
        ConnectionAddr::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
        _ => bail!("unsupported Redis transport"),
    };
    let (client_side, bridge) = tokio::io::duplex(8192);
    let (source, mut sink) = tokio::io::split(stream);
    let (mut bridge_read, bridge_write) = tokio::io::split(bridge);
    let gate_task = tokio::spawn(async move {
        let _ = gate(source, bridge_write).await;
    });
    let write_task = tokio::spawn(async move {
        let _ = tokio::io::copy(&mut bridge_read, &mut sink).await;
    });
    let mut tasks = ConnectionTasks(vec![gate_task, write_task]);
    let settings = info.redis_settings().clone().set_protocol(protocol);
    let result = MultiplexedConnection::new_with_config(&settings, client_side, config).await;
    match result {
        Ok((conn, driver)) => {
            tasks.0.push(tokio::spawn(driver));
            Ok(Connection {
                conn,
                _tasks: tasks,
            })
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    #[tokio::test]
    async fn framed_input_is_bounded_and_fragmentation_safe() {
        let (mut src, input) = tokio::io::duplex(128);
        let (output, mut dst) = tokio::io::duplex(128);
        let task = tokio::spawn(gate(input, output));
        for byte in b"$3\r\nfoo\r\n+OK\r\n" {
            src.write_all(&[*byte]).await.unwrap();
        }
        let mut bytes = vec![0; 14];
        dst.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"$3\r\nfoo\r\n+OK\r\n");
        drop(src);
        assert!(task.await.unwrap().is_ok());
    }
    #[tokio::test]
    async fn rejects_oversized_frame_before_delivery() {
        let (mut src, input) = tokio::io::duplex(8192);
        let (output, mut dst) = tokio::io::duplex(8192);
        let task = tokio::spawn(gate(input, output));
        let writer = tokio::spawn(async move {
            let _ = src
                .write_all(format!("${}\r\n", MAX_FRAME * 10).as_bytes())
                .await;
            let _ = src.write_all(&vec![b'x'; MAX_FRAME]).await;
        });
        let mut bytes = Vec::new();
        dst.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.is_empty());
        assert!(task.await.unwrap().is_err());
        writer.await.unwrap();
    }
}
