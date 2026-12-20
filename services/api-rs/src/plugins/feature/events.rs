//! Tells features what members did, in order and until they have heard it (`heard.rs` writes it down).
use super::*;

const AT_A_TIME: i64 = 100;
/// More than this is dropped, and so is what is older than a week. That somebody left never is.
const KEPT: i64 = 10_000;
const FIRST_PAUSE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const LONGEST_PAUSE: Duration = Duration::from_secs(3600);
const LOOK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

pub(super) async fn run(state: &State, id: &str) {
    let (mut pause, mut news) = (FIRST_PAUSE, heard::news());
    loop {
        news.borrow_and_update();
        let kit = find(state, id).await.ok().flatten().filter(Kit::works);
        let sent = match &kit { Some(kit) => deliver(state, kit).await, None => Ok(0) };
        let wait = match sent {
            Ok(sent) => {
                pause = FIRST_PAUSE;
                if sent as i64 == AT_A_TIME { continue; }
                LOOK
            }
            Err(()) => {
                let wait = pause;
                pause = (pause * 2).min(LONGEST_PAUSE);
                wait
            }
        };
        let back = async { match &kit { Some(kit) => kit.live.back.notified().await, None => std::future::pending().await } };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = back => pause = FIRST_PAUSE,
            // What was just written down is there once its transaction is over.
            _ = news.changed(), if sent.is_ok() => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

type Row = (i64, Uuid, String, String, Option<Uuid>, Value, DateTime<Utc>, Option<String>, Option<Value>, Option<bool>);

async fn deliver(state: &State, kit: &Kit) -> Result<usize, ()> {
    let (db, id) = (&state.db, kit.plugin.id);
    let dropped = sqlx::query(
        "DELETE FROM plugin_events WHERE plugin_id=$1 AND kind<>'left' AND (at<now()-interval '7 days' OR n<=(SELECT n FROM plugin_events WHERE plugin_id=$1 ORDER BY n DESC OFFSET $2 LIMIT 1))",
    ).bind(id).bind(KEPT).execute(db).await.map_err(drop)?.rows_affected();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT e.n,e.id,e.kind,e.alias,e.track_id,e.data,e.at,u.name,m.settings,m.enabled FROM plugin_events e LEFT JOIN plugin_members m ON m.plugin_id=e.plugin_id AND m.alias=e.alias \
         LEFT JOIN users u ON u.id=m.user_id WHERE e.plugin_id=$1 ORDER BY e.n LIMIT $2",
    ).bind(id).bind(AT_A_TIME).fetch_all(db).await.map_err(drop)?;
    if rows.is_empty() { return Ok(0); }
    let songs = ask::known_songs(state, None, &rows.iter().filter_map(|row| row.4).collect::<Vec<_>>()).await.map_err(drop)?;
    let events: Vec<Value> = rows.iter().filter_map(|(_, id, kind, alias, track, data, at, name, stored, on)| {
        let began = data["began"].as_i64().unwrap_or_else(|| at.timestamp_millis());
        let mut event = json!({"id": id, "kind": kind, "at": began});
        if kind == "left" {
            (event["who"], event["why"]) = (json!({"id": alias}), data["why"].clone());
            return Some(event);
        }
        event["who"] = ask::who(kit, alias, name.as_deref(), &settings::object(stored.clone().unwrap_or_default()));
        if kind == "settings" { event["on"] = json!(on.unwrap_or_default()); }
        if let Some(track) = track {
            // A song that is gone from Mint can't be told about any more.
            event["song"] = json!(songs.get(track)?);
        }
        if kind == "played" { (event["listened"], event["completed"]) = (data["listened"].clone(), data["completed"].clone()); }
        Some(event)
    }).collect();
    if !events.is_empty() {
        let question = json!({"events": events, "server": settings::for_plugin(db, kit).await.map_err(drop)?});
        if let Err(why) = kit.program.feature_ask(Question::Events, &question).await {
            kit.note(db, &match why { Refusal::Trouble(why) => ask::unreachable(&why).to_owned(), other => format!("It wouldn’t take what happened in Mint: {other}.") }).await;
            return Err(());
        }
    }
    sqlx::query("DELETE FROM plugin_events WHERE n=ANY($1)").bind(rows.iter().map(|row| row.0).collect::<Vec<_>>()).execute(db).await.map_err(drop)?;
    if dropped > 0 { kit.note(db, &format!("It missed {dropped} things that happened in Mint while it wasn’t there.")).await; }
    Ok(rows.len())
}
