use anyhow::Result;
use mint_realtime::{run, Config};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    let config = Config::from_env()?;
    let addr = std::env::var("REALTIME_RS_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:3001".into())
        .parse::<std::net::SocketAddr>()?;
    let listener = TcpListener::bind(addr).await?;
    println!("realtime listening on {}", listener.local_addr()?);
    run(listener, config, async {
        #[cfg(unix)]
        {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("install SIGTERM handler");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    })
    .await
}
