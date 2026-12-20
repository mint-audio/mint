use mint_native_api::{router, Config, State};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let browser_queue = match std::env::var("MINT_API_BROWSER_QUEUE").as_deref() {
        Ok("true") => true,
        Err(std::env::VarError::NotPresent) | Ok("false") => false,
        _ => anyhow::bail!("MINT_API_BROWSER_QUEUE must be true or false"),
    };
    let config = Config::from_env()?;
    let listener = tokio::net::TcpListener::bind(
        std::env::var("LISTEN").unwrap_or_else(|_| "127.0.0.1:8082".into()),
    )
    .await?;
    let state = State::connect(config)
        .await?
        .with_browser_queue(browser_queue);
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        #[cfg(unix)]
        {
            if let Ok(mut term) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            } else {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
