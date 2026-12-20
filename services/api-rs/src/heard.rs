//! What members do, written down for the plugins that are features of Mint and asked to hear it
//! (`plugins/feature/events.rs` passes it on). It goes into the same transaction as what happened, so
//! nothing is told that didn't happen and nothing that did is lost.
use serde_json::{json, Value};
use sqlx::PgConnection;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{LazyLock, RwLock},
};
use tokio::sync::watch;
use uuid::Uuid;

/// What each feature asked to hear, by its key in `plugins`.
static HEARS: RwLock<BTreeMap<String, BTreeSet<String>>> = RwLock::new(BTreeMap::new());
/// Goes up whenever something was written down.
static NEWER: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

/// A name for a member that only one feature knows.
pub const ALIAS: &str = "'m_'||translate(encode(uuid_send(gen_random_uuid()),'base64'),'+/=','-_')";

pub fn set(key: &str, hears: BTreeSet<String>) {
    HEARS.write().unwrap_or_else(|e| e.into_inner()).insert(key.to_owned(), hears);
}

pub fn news() -> watch::Receiver<u64> {
    NEWER.subscribe()
}

fn wake() {
    NEWER.send_modify(|n| *n += 1);
}

/// `kind` is `played`, `liked` or `unliked`. Without a feature that hears it this costs nothing.
pub async fn note(conn: &mut PgConnection, user: Uuid, kind: &str, track: Uuid, about: Value) -> sqlx::Result<()> {
    let keys: Vec<String> = {
        let all = HEARS.read().unwrap_or_else(|e| e.into_inner());
        all.iter().filter(|(_, hears)| hears.contains(kind)).map(|(key, _)| key.clone()).collect()
    };
    if keys.is_empty() {
        return Ok(());
    }
    sqlx::query(&format!(
        "WITH who AS (
           INSERT INTO plugin_members(plugin_id,user_id,alias) SELECT id,$2,{ALIAS} FROM plugins WHERE key=ANY($1) AND enabled ORDER BY id
           ON CONFLICT (plugin_id,user_id) DO UPDATE SET alias=plugin_members.alias RETURNING plugin_id,alias,enabled
         ) INSERT INTO plugin_events(plugin_id,kind,alias,track_id,data) SELECT plugin_id,$3,alias,$4,$5 FROM who WHERE enabled"
    ))
    .bind(keys)
    .bind(user)
    .bind(kind)
    .bind(track)
    .bind(about)
    .execute(conn)
    .await?;
    wake();
    Ok(())
}

/// Tells features to forget a member: all of them, or only `plugin`. What they haven't heard yet about
/// the member they don't hear any more.
pub async fn left(conn: &mut PgConnection, user: Uuid, plugin: Option<Uuid>, why: &str) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM plugin_events e USING plugin_members m
         WHERE m.user_id=$1 AND ($2::uuid IS NULL OR m.plugin_id=$2) AND e.plugin_id=m.plugin_id AND e.alias=m.alias AND e.kind<>'left'",
    )
    .bind(user)
    .bind(plugin)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO plugin_events(plugin_id,kind,alias,data) SELECT plugin_id,'left',alias,$3 FROM plugin_members
         WHERE user_id=$1 AND ($2::uuid IS NULL OR plugin_id=$2)",
    )
    .bind(user)
    .bind(plugin)
    .bind(json!({"why": why}))
    .execute(conn)
    .await?;
    wake();
    Ok(())
}

/// A member changed their settings for a feature.
pub async fn settings(conn: &mut PgConnection, user: Uuid, plugin: Uuid) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO plugin_events(plugin_id,kind,alias) SELECT plugin_id,'settings',alias FROM plugin_members WHERE user_id=$1 AND plugin_id=$2")
        .bind(user)
        .bind(plugin)
        .execute(conn)
        .await?;
    wake();
    Ok(())
}
