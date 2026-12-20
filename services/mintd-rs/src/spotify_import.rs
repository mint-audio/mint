//! Exclusive supervisor for what people bring over from other services.

use std::{str::FromStr, sync::Arc, time::Duration};

use anyhow::{anyhow, Result};
use mint_pipeline_index::{
    acquisition::{import_resolution::Sources, suppliers::Suppliers},
    spotify_import::Services,
};
use sqlx::{ConnectOptions, Connection};
use tokio::sync::watch;

pub struct Options {
    pub database: String,
    pub key: String,
    pub catalog: Option<String>,
    pub authorized: bool,
    /// Songs from plugins with music of their own, where the API runs too.
    pub plugins: Option<Arc<dyn Suppliers>>,
    /// The plugins that read other services, where the API runs too.
    pub services: Option<Arc<dyn Services>>,
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|requested| *requested).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn readers(
    pool: &sqlx::PgPool,
    key: &str,
    services: Option<&dyn Services>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let Some(services) = services else {
        stopped(&mut stop).await;
        return Ok(());
    };
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        if mint_pipeline_index::spotify_import::read_once(pool, key, services, &stop)
            .await
            .is_err()
        {
            mint_native_api::telemetry::record("server", "error", "Import reader failed", "mintd spotify_import readers");
            eprintln!("Import reader failed; it will retry.");
        }
        tokio::select! {
            _ = stopped(&mut stop) => return Ok(()),
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
}

async fn items(
    pool: &sqlx::PgPool,
    options: &Options,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        let sources = Sources {
            catalog: options.catalog.as_deref(),
            authorized: options.authorized,
            plugins: options.plugins.as_ref(),
        };
        if mint_pipeline_index::spotify_import_items::tick(pool, sources, &stop)
            .await
            .is_err()
        {
            mint_native_api::telemetry::record("server", "error", "Import processing failed", "mintd spotify_import items");
            eprintln!("Import processing failed; it will retry.");
        }
        tokio::select! {
            _ = stopped(&mut stop) => return Ok(()),
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
        }
    }
}

/// Holds a session lock for the entire worker lifetime. Legacy Node workers
/// must be stopped and drained; they do not take this lock.
pub async fn run(options: Options, stop: watch::Receiver<bool>) -> Result<()> {
    if *stop.borrow() {
        return Ok(());
    }
    let db = sqlx::postgres::PgConnectOptions::from_str(&options.database)
        .map_err(|_| anyhow!("Invalid import database configuration"))?
        .disable_statement_logging();
    let mut lock = sqlx::PgConnection::connect_with(&db)
        .await
        .map_err(|_| anyhow!("Import lock unavailable"))?;
    let acquired: bool = sqlx::query_scalar(
        "select pg_try_advisory_lock(hashtextextended('mint-spotify-import',784))",
    )
    .fetch_one(&mut lock)
    .await
    .map_err(|_| anyhow!("Import lock unavailable"))?;
    if !acquired {
        return Err(anyhow!("Another import worker is running"));
    }
    let pool = super::connect_mint_database(&options.database).await?;
    let result = tokio::try_join!(
        readers(&pool, &options.key, options.services.as_deref(), stop.clone()),
        items(&pool, &options, stop)
    );
    pool.close().await;
    drop(lock);
    result.map(|_| ())
}
