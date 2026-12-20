//! Upgrading a database built from the original `0000_init` baseline.
//! Runs only against a throwaway copy named by BOOTSTRAP_UPGRADE_TEST_URL (never a live install).
use mint_bootstrap::{migrate, verify};
use sqlx::PgPool;

#[tokio::test(flavor = "multi_thread")]
async fn original_baseline_upgrades_in_place() -> anyhow::Result<()> {
    let Ok(url) = std::env::var("BOOTSTRAP_UPGRADE_TEST_URL") else {
        return Ok(());
    };
    let pool = PgPool::connect(&url).await?;
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM public.users")
        .fetch_one(&pool)
        .await?;
    migrate(&pool).await?;
    verify(&pool).await?;
    // A second run is a no-op, and nothing existing was touched.
    assert_eq!(migrate(&pool).await?.applied, 0);
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM public.users")
        .fetch_one(&pool)
        .await?;
    assert_eq!(users, after);
    let jams: bool = sqlx::query_scalar("SELECT to_regclass('public.jams') IS NOT NULL")
        .fetch_one(&pool)
        .await?;
    assert!(jams);
    Ok(())
}
