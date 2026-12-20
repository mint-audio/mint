//! "On the move": about an hour of songs in step with a walk, a jog or a run, easy at both ends.
use super::{discovery, error, music_state_routes as routes, recommend::Flow, taste, unavailable, State};
use axum::{
    extract::{RawQuery, State as AxumState},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;
use uuid::Uuid;

/// Steps a minute.
const PACES: [(&str, f64); 3] = [("walk", 115.0), ("jog", 155.0), ("run", 172.0)];
/// How far a song may be from the pace: six percent still feels in step.
const SLACK: f64 = 0.06;
const SECONDS: i64 = 3600;
/// Enough songs for `SECONDS`, even short ones.
const SONGS: usize = 40;

/// Whether a song's beat falls on every step, every other step or twice a step. That also covers
/// tempos measured at half or double speed.
fn in_step(bpm: f64, pace: f64) -> bool {
    [1.0, 2.0, 0.5].iter().any(|times| (bpm * times / pace).ln().abs() <= SLACK)
}

async fn mix(state: &State, user: Uuid, pace: f64) -> Result<Vec<discovery::DiscoveryItem>, discovery::DiscoveryError> {
    // Songs the listener knows, then others, artists they know first. Tempos are read only from these few.
    let rows: Vec<(Uuid, String, bool, Option<f64>)> = sqlx::query_as(&format!(
        "WITH known AS MATERIALIZED (SELECT t.id,t.artist FROM ({known}) k JOIN tracks t ON t.id=k.track_id), \
         pool AS MATERIALIZED ( \
           (SELECT t.id,false AS fresh,true AS near FROM known t ORDER BY {daily} LIMIT 1500) UNION ALL \
           (SELECT t.id,true,t.artist IN (SELECT artist FROM known) AS near FROM tracks t \
             WHERE t.stage IN ('ready','analyzing') AND t.id NOT IN (SELECT id FROM known) ORDER BY near DESC,{daily} LIMIT 1500)) \
         SELECT t.id,t.artist,p.fresh,(a.result->'tempo'->>'bpm')::float8 FROM pool p JOIN tracks t ON t.id=p.id \
         JOIN track_analysis a ON a.track_id=t.id \
         WHERE a.status NOT IN ('failed','cancelled') AND a.version>=2 AND {allowed} \
           AND coalesce(t.duration_sec,t.existing_duration_sec,200) BETWEEN 60 AND 900 \
         ORDER BY p.fresh,p.near DESC,{daily}",
        known = taste::known("$1"),
        daily = discovery::DAILY_ORDER.replace("$2", "$1"),
        allowed = taste::allowed("=$1"),
    ))
    .bind(user)
    .fetch_all(&state.db)
    .await?;
    let fitting: Vec<_> = rows.into_iter().filter(|row| row.3.is_some_and(|bpm| in_step(bpm, pace))).collect();
    let picks: Vec<(String, bool)> = fitting.iter().map(|row| (row.1.clone(), row.2)).collect();
    // A few spare, for files that can't play.
    let songs = discovery::blend(&picks, SONGS * 2)
        .into_iter()
        .map(|at| (fitting[at].0, "In step".to_owned()))
        .collect();
    let mut items = discovery::pick(&state.db, user, &state.music_dir, state.acquired_dir.as_deref(), songs).await?;
    let mut length = 0;
    let mut wanted = 0;
    while wanted < items.len().min(SONGS) && length < SECONDS {
        length += i64::from(items[wanted].track.duration_sec.unwrap_or(200));
        wanted += 1;
    }
    items.truncate(wanted);
    let ids: Vec<Uuid> = items.iter().map(|item| item.track.id).collect();
    let order = discovery::arrange(&state.db, user, &ids, Flow::Workout, ids.len()).await?;
    items.sort_by_key(|item| order.iter().position(|id| *id == item.track.id));
    Ok(items)
}

/// `GET /api/music/pace?period=walk|jog|run`
pub(super) async fn show(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let session = match routes::browser_authorize(&state, &headers, &Method::GET).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let asked = query.as_deref().unwrap_or("period=walk");
    let Some((name, pace)) = PACES.into_iter().find(|(name, _)| asked.strip_prefix("period=") == Some(name)) else {
        return error(StatusCode::BAD_REQUEST, "Pick walk, jog or run.");
    };
    match timeout(Duration::from_secs(20), mix(&state, session.user_id, pace)).await {
        Ok(Ok(items)) => Json(json!({"period": name, "items": items})).into_response(),
        _ => unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_and_double_time_songs_are_in_step() {
        for bpm in [172.0, 86.0, 165.0, 181.0] {
            assert!(in_step(bpm, 172.0), "{bpm}");
        }
        for bpm in [120.0, 155.0, 100.0, 0.0, -1.0] {
            assert!(!in_step(bpm, 172.0), "{bpm}");
        }
        assert!(in_step(230.0, 115.0));
    }

    #[tokio::test]
    async fn a_mix_keeps_the_pace_and_leaves_out_what_was_blocked() -> anyhow::Result<()> {
        use crate::analysis_read::tests::{isolated_database, state};
        let (scratch, _postgres, pool) = isolated_database().await?;
        let state = state(pool.clone(), &scratch.0);
        let root = state.music_dir.to_str().unwrap().to_owned();
        let user = Uuid::from_u128(1);
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'a@example.test','Fixture','unused','active')")
            .bind(user).execute(&pool).await?;
        for (title, artist, bpm, energy) in [
            ("Walk", "A", 115.0, 0.5), ("Run", "B", 172.0, 0.9), ("Half", "C", 86.0, 0.4), ("Blocked", "D", 172.0, 0.5),
        ] {
            sqlx::query("WITH t AS (INSERT INTO tracks(title,artist,stage,duration_sec,existing_library_key,existing_file_path) \
                 VALUES($1,$2,'ready',200,'mint-fs:'||$1||'.mp3',$3||'/'||$1||'.mp3') RETURNING id) \
                 INSERT INTO track_analysis(track_id,version,status,result) SELECT id,2,'complete',$4 FROM t")
                .bind(title).bind(artist).bind(&root)
                .bind(json!({"tempo": {"bpm": bpm}, "attributes": {"energy": energy}}))
                .execute(&pool).await?;
        }
        sqlx::query("INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,'d')").bind(user).execute(&pool).await?;
        let titles = async |pace| {
            let mut titles: Vec<_> = mix(&state, user, pace).await.unwrap().into_iter().map(|item| item.track.title).collect();
            titles.sort();
            titles
        };
        assert_eq!(titles(172.0).await, ["Half", "Run"]);
        assert_eq!(titles(115.0).await, ["Walk"]);
        assert!(titles(155.0).await.is_empty());
        Ok(())
    }

    /// Here for the measured songs: the queue's own tests share its file with other crates.
    #[tokio::test]
    async fn mix_it_orders_a_queue_by_sound_and_can_be_undone() -> anyhow::Result<()> {
        use crate::analysis_read::tests::{isolated_database, state};
        use crate::playback_queue::{edit_queue_in, open_queue, QueueEditRequest, QueueOpen};
        let (scratch, _postgres, pool) = isolated_database().await?;
        let state = state(pool.clone(), &scratch.0);
        let (root, acquired, user) = (&state.music_dir, state.acquired_dir.as_deref(), Uuid::from_u128(1));
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'a@example.test','Fixture','unused','active')")
            .bind(user).execute(&pool).await?;
        let title = |n: usize| format!("S{n}");
        for n in 0..12 {
            // Neighbours sound alike, except that the last song was never measured.
            sqlx::query("WITH t AS (INSERT INTO tracks(title,artist,album,stage,existing_library_key,existing_file_path) \
                 VALUES($1,$1,$1,'ready','mint-fs:'||$1||'.mp3',$2||'/'||$1||'.mp3') RETURNING id) \
                 INSERT INTO track_analysis(track_id,version,status,result) SELECT id,2,'complete',$3 FROM t WHERE $4")
                .bind(title(n)).bind(root.to_str().unwrap())
                .bind(json!({"tempo": {"bpm": 120}, "similarity": {"vector": [n as f64 / 10.0, 1.0], "confidence": 0.9}}))
                .bind(n < 11)
                .execute(&pool).await?;
        }
        let open = |body| open_queue(&pool, user, root, acquired, serde_json::from_value::<QueueOpen>(body).unwrap());
        let plain = open(json!({"collection": {"kind": "library"}, "shuffle": false})).await.unwrap();
        let before: Vec<_> = plain.items.iter().map(|item| item.title.clone()).collect();
        let edit = async |edit, revision, current| {
            let mut tx = pool.begin().await.unwrap();
            let input: QueueEditRequest = serde_json::from_value(json!({"revision": revision, "currentId": current, "edit": edit})).unwrap();
            let page = edit_queue_in(&mut tx, user, root, acquired, plain.context.id, input).await.unwrap();
            tx.commit().await.unwrap();
            page
        };
        let current = plain.items[0].queue_id;
        assert_eq!(before[0], "S0");
        let mixed = edit(json!({"action": "shuffle", "enabled": true, "mode": "mix"}), plain.context.revision, current).await;
        let titles: Vec<_> = mixed.items.iter().map(|item| item.title.clone()).collect();
        assert_eq!(titles, (0..12).map(title).collect::<Vec<_>>());
        let undone = edit(json!({"action": "shuffle", "enabled": false}), mixed.context.revision, current).await;
        assert_eq!(undone.items.iter().map(|item| item.title.clone()).collect::<Vec<_>>(), before);
        let opened = open(json!({"collection": {"kind": "library"}, "shuffle": true, "shuffleMode": "mix"})).await.unwrap();
        assert!(opened.context.shuffle && opened.items.len() == 12);
        Ok(())
    }
}
