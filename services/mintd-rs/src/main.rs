use anyhow::{Context, Result};

fn main() -> Result<()> {
    serve(mintd_rs::plugins::find())
}

#[tokio::main]
async fn serve(plugins: mint_plugin::Local) -> Result<()> {
    #[cfg(unix)]
    let (mut interrupt, mut terminate) = (
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .context("cannot register SIGINT")?,
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .context("cannot register SIGTERM")?,
    );
    mintd_rs::run(plugins, async move {
        #[cfg(unix)]
        tokio::select! {
            value = interrupt.recv() => { value.context("SIGINT handler stopped")?; },
            value = terminate.recv() => { value.context("SIGTERM handler stopped")?; },
        }
        #[cfg(not(unix))]
        tokio::signal::ctrl_c()
            .await
            .context("cannot receive Ctrl-C")?;
        Ok(())
    })
    .await
}
