#[allow(dead_code)]
#[path = "../src/local_track.rs"]
mod local_track;
#[allow(dead_code)]
#[path = "../src/happened.rs"]
mod happened;
#[allow(dead_code)]
#[path = "../src/heard.rs"]
mod heard;
#[allow(dead_code)]
#[path = "../src/music_state.rs"]
mod music_state;
#[allow(dead_code)]
#[path = "../src/discovery.rs"]
mod discovery;
#[allow(dead_code)]
#[path = "../src/recommend.rs"]
mod recommend;
#[path = "../src/song_sort.rs"]
mod song_sort;
#[allow(dead_code)]
#[path = "../src/playback_queue.rs"]
mod playback_queue;
#[allow(dead_code)]
#[path = "../src/taste.rs"]
mod taste;

use anyhow::{ensure, Context, Result};
use chrono::{Duration, Utc};
use futures_util::FutureExt;
use music_state::*;
use sqlx::{postgres::PgPoolOptions, PgPool};
use uuid::Uuid;

fn test_url(input: &str) -> Result<url::Url> {
    let url = url::Url::parse(input).map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
    let authority = input
        .split_once("://")
        .map(|(_, v)| v.split('/').next().unwrap_or(""))
        .and_then(|v| v.rsplit('@').next())
        .unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|b| b.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && url.path() == "/mint_library_test"
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid music-state test target"
    );
    Ok(url)
}

#[test]
fn url_guard() {
    for bad in [
        "postgres://u:p@localhost/mint_library_test",
        "postgres://u:p@127.1/mint_library_test",
        "postgres://u:p@127.0.0.1/mint_library_test_other",
        "postgres://u:p@127.0.0.1/mint_library_test?host=remote",
        "postgres://u:p@127.0.0.1/mint_library_test#x",
    ] {
        assert!(test_url(bad).is_err());
    }
    assert!(test_url("postgres://u:p@127.0.0.1:55439/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

fn event(id: Uuid, track: Uuid, ms: i64, started: Option<chrono::DateTime<Utc>>) -> HistoryInput {
    HistoryInput {
        event_id: id,
        track_id: track,
        listened_ms: ms,
        completed: true,
        started_at: started,
    }
}

async fn upload_privacy(pool: &PgPool) -> Result<()> {
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('private-state-owner@example.invalid','Owner','x'),('private-state-other@example.invalid','Other','x') RETURNING id").fetch_all(pool).await?;
    let (owner, other) = (users[0], users[1]);
    let events: Vec<Uuid> =
        sqlx::query_scalar("SELECT gen_random_uuid() FROM generate_series(1,3)")
            .fetch_all(pool)
            .await?;
    let private: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage,file_path,duration_sec) VALUES ('Private upload','Artist','upload','ready','/synthetic/private.mp3',10) RETURNING id").fetch_one(pool).await?;
    let orphan: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage,file_path) VALUES ('Orphan upload','Artist','upload','ready','/synthetic/orphan.mp3') RETURNING id").fetch_one(pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')")
        .bind(owner)
        .bind(private)
        .execute(pool)
        .await?;
    set_like(pool, owner, private, true).await?;
    assert!(matches!(
        set_like(pool, other, private, true).await,
        Err(MusicStateError::NotFound(_))
    ));
    assert!(matches!(
        set_like(pool, owner, orphan, true).await,
        Err(MusicStateError::NotFound(_))
    ));
    assert!(record_history(pool, owner, event(events[0], private, 5000, None)).await?);
    assert!(matches!(
        record_history(pool, other, event(events[1], private, 5000, None)).await,
        Err(MusicStateError::NotFound(_))
    ));
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2)")
        .bind(other)
        .bind(private)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO music_history(id,user_id,track_id,listened_ms,completed) VALUES($1,$2,$3,5000,false)").bind(events[2]).bind(other).bind(private).execute(pool).await?;
    assert!(music_profile(pool, other).await?.likes.is_empty());
    assert!(list_likes(pool, other).await?.is_empty());
    assert!(list_history(pool, other, 0).await?.is_empty());
    assert_eq!(
        playlist_library_search(pool, owner, "Private upload", 0)
            .await?
            .tracks
            .len(),
        1
    );
    assert!(playlist_library_search(pool, other, "Private upload", 0)
        .await?
        .tracks
        .is_empty());
    Ok(())
}

async fn exercise(pool: &PgPool) -> Result<()> {
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('state-a@example.invalid','A','x'),('state-b@example.invalid','B','x') RETURNING id").fetch_all(pool).await?;
    let (a, b) = (users[0], users[1]);
    let t: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,duration_sec,file_path,source,artwork_url) VALUES('Song','Artist','ready',10,'/synthetic/song','cobalt','https://example.invalid/art') RETURNING id").fetch_one(pool).await?;
    let unplayable: Uuid = sqlx::query_scalar(
        "INSERT INTO tracks(title,artist,stage) VALUES('Pending','Artist','queued') RETURNING id",
    )
    .fetch_one(pool)
    .await?;
    let missing: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let ev: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    assert!(!music_profile(pool, a).await?.private_session);
    set_like(pool, a, t, true).await?;
    set_like(pool, a, t, true).await?;
    set_exclusion(pool, a, t, true).await?;
    set_exclusion(pool, a, t, true).await?;
    assert!(matches!(
        set_like(pool, a, missing, true).await,
        Err(MusicStateError::NotFound(_))
    ));
    assert!(set_exclusion(pool, a, missing, true).await.is_err());
    assert_eq!(music_profile(pool, a).await?.likes, vec![t]);
    assert_eq!(music_profile(pool, a).await?.exclusions, vec![t]);
    assert!(music_profile(pool, b).await?.likes.is_empty());
    let likes = list_likes(pool, a).await?;
    assert_eq!(likes[0].id, t);
    assert_eq!(likes[0].source.as_deref(), Some("cobalt"));
    assert_eq!(likes[0].artwork_url, format!("/api/artwork/{t}"));
    assert!(list_likes(pool, b).await?.is_empty());
    set_like(pool, b, t, false).await?;
    set_exclusion(pool, b, t, false).await?;
    assert_eq!(music_profile(pool, a).await?.likes, vec![t]);
    assert!(!record_history(pool, a, event(ev, t, 999, None)).await?);
    assert!(matches!(
        record_history(pool, a, event(ev, t, 86_400_001, None)).await,
        Err(MusicStateError::Invalid(_))
    ));
    assert!(matches!(
        record_history(pool, a, event(ev, unplayable, 5000, None)).await,
        Err(MusicStateError::NotFound(_))
    ));
    assert!(matches!(
        record_history(
            pool,
            a,
            event(ev, t, 5000, Some(Utc::now() + Duration::minutes(1)))
        )
        .await,
        Err(MusicStateError::Invalid(_))
    ));
    assert!(record_history(pool, a, event(ev, t, 11000, None)).await?);
    assert!(!record_history(pool, a, event(ev, t, 11000, None)).await?);
    assert!(!record_history(pool, b, event(ev, t, 11000, None)).await?);
    let entries = list_history(pool, a, 0).await?;
    assert_eq!(
        (
            entries.len(),
            entries[0].event.listened_ms,
            entries[0].event.completed
        ),
        (1, 10000, true)
    );
    assert!(list_history(pool, b, 0).await?.is_empty());
    assert!(list_history(pool, a, 10001).await.is_err());
    let before = Utc::now() - Duration::seconds(1);
    set_private_session(pool, a, true).await?;
    assert!(!record_history(pool, a, event(missing, t, 5000, Some(Utc::now()))).await?);
    set_private_session(pool, a, false).await?;
    assert!(!record_history(pool, a, event(missing, t, 5000, None)).await?);
    assert!(!record_history(pool, a, event(missing, t, 5000, Some(before))).await?);
    assert!(record_history(pool, a, event(missing, t, 5000, Some(Utc::now()))).await?);
    assert!(!list_history(pool, a, 0).await?[0].event.completed);
    delete_history(pool, b, Some(ev)).await?;
    assert_eq!(list_history(pool, a, 0).await?.len(), 2);
    let stale = Utc::now() - Duration::seconds(1);
    delete_history(pool, a, Some(ev)).await?;
    assert_eq!(list_history(pool, a, 0).await?.len(), 1);
    assert!(!record_history(pool, a, event(ev, t, 9000, Some(stale))).await?);
    delete_history(pool, a, None).await?;
    assert!(list_history(pool, a, 0).await?.is_empty());
    // A recorder waiting on a privacy mutation must observe the committed boundary.
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE music_preferences SET private_session=true,history_after=$2 WHERE user_id=$1",
    )
    .bind(a)
    .bind(Utc::now())
    .execute(&mut *tx)
    .await?;
    let waiting_pool = pool.clone();
    let mut waiting = tokio::spawn(async move {
        record_history(&waiting_pool, a, event(ev, t, 9000, Some(Utc::now()))).await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut waiting)
            .await
            .is_err()
    );
    tx.commit().await?;
    assert!(!waiting.await??);
    set_private_session(pool, a, false).await?;
    set_like(pool, a, t, false).await?;
    set_exclusion(pool, a, t, false).await?;
    assert!(music_profile(pool, a).await?.likes.is_empty());
    assert!(music_profile(pool, a).await?.exclusions.is_empty());

    sqlx::query("INSERT INTO tracks(title,artist) SELECT 'Imported '||n,'Artist' FROM generate_series(1,102) n").execute(pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,liked_at) SELECT $1,id,'2020-01-01T00:00:00Z' FROM tracks WHERE title LIKE 'Imported %'").bind(a).execute(pool).await?;
    let first = imported_like_candidates(pool, a, None).await?;
    assert_eq!(first.tracks.len(), 100);
    let next = imported_like_candidates(pool, a, first.next_cursor.as_deref()).await?;
    assert_eq!(next.tracks.len(), 2);
    assert!(next.next_cursor.is_none());
    assert!(first
        .tracks
        .iter()
        .all(|t| next.tracks.iter().all(|n| n.id != t.id)));
    set_like(pool, a, first.tracks[0].id, true).await?;
    assert_eq!(
        imported_like_candidates(pool, a, None).await?.tracks.len(),
        100
    );
    assert!(imported_like_candidates(pool, b, None)
        .await?
        .tracks
        .is_empty());
    assert!(matches!(
        imported_like_candidates(pool, a, Some("bad")).await,
        Err(MusicStateError::Invalid(_))
    ));
    Ok(())
}

async fn hardening(pool: &PgPool) -> Result<()> {
    let user: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('state-hardening@example.invalid','Hardening','x') RETURNING id").fetch_one(pool).await?;
    let track: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,duration_sec,file_path) VALUES('Valid','Artist','ready',10,'/synthetic/song') RETURNING id").fetch_one(pool).await?;
    let event_id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let nonexistent: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let err = set_exclusion(pool, user, nonexistent, true)
        .await
        .unwrap_err();
    assert!(matches!(err, MusicStateError::NotFound("Song not found.")));
    set_like(pool, user, track, true).await?;
    sqlx::query("UPDATE tracks SET progress='NaN'::real WHERE id=$1")
        .bind(track)
        .execute(pool)
        .await?;
    assert!(matches!(
        list_likes(pool, user).await,
        Err(MusicStateError::Unavailable)
    ));
    assert!(matches!(
        record_history(pool, user, event(event_id, track, 5000, None)).await,
        Err(MusicStateError::Unavailable)
    ));
    assert!(list_history(pool, user, 0).await?.is_empty());
    for (duration, existing) in [(Some(-1_i32), None), (Some(10), Some(-1)), (None, Some(-1))] {
        sqlx::query(
            "UPDATE tracks SET progress=0,duration_sec=$2,existing_duration_sec=$3 WHERE id=$1",
        )
        .bind(track)
        .bind(duration)
        .bind(existing)
        .execute(pool)
        .await?;
        assert!(matches!(
            record_history(pool, user, event(event_id, track, 5000, None)).await,
            Err(MusicStateError::Unavailable)
        ));
    }
    assert!(list_history(pool, user, 0).await?.is_empty());
    sqlx::query("UPDATE tracks SET duration_sec=10,existing_duration_sec=NULL WHERE id=$1")
        .bind(track)
        .execute(pool)
        .await?;
    assert!(record_history(pool, user, event(event_id, track, 5000, None)).await?);
    sqlx::query("UPDATE tracks SET title=repeat('é',8193) WHERE id=$1")
        .bind(track)
        .execute(pool)
        .await?;
    assert!(matches!(
        list_likes(pool, user).await,
        Err(MusicStateError::Unavailable)
    ));
    assert!(matches!(
        list_history(pool, user, 0).await,
        Err(MusicStateError::Unavailable)
    ));
    set_like(pool, user, track, false).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id) VALUES($1,$2)")
        .bind(user)
        .bind(track)
        .execute(pool)
        .await?;
    assert!(matches!(
        imported_like_candidates(pool, user, None).await,
        Err(MusicStateError::Unavailable)
    ));

    // Both unpaged profile arrays fail explicitly instead of returning partial data.
    sqlx::query("INSERT INTO tracks(title,artist) SELECT 'Overflow '||n,'Artist' FROM generate_series(1,10001) n").execute(pool).await?;
    sqlx::query("INSERT INTO music_likes(user_id,track_id) SELECT $1,id FROM tracks WHERE title LIKE 'Overflow %'").bind(user).execute(pool).await?;
    assert!(matches!(
        music_profile(pool, user).await,
        Err(MusicStateError::Unavailable)
    ));
    sqlx::query("DELETE FROM music_likes WHERE user_id=$1")
        .bind(user)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO music_exclusions(user_id,track_id) SELECT $1,id FROM tracks WHERE title LIKE 'Overflow %'").bind(user).execute(pool).await?;
    assert!(matches!(
        music_profile(pool, user).await,
        Err(MusicStateError::Unavailable)
    ));

    let mut lock = pool.begin().await?;
    sqlx::query("SELECT user_id FROM music_preferences WHERE user_id=$1 FOR UPDATE")
        .bind(user)
        .fetch_one(&mut *lock)
        .await?;
    let started = std::time::Instant::now();
    let blocked = set_private_session(pool, user, true).await;
    assert!(matches!(blocked, Err(MusicStateError::Unavailable)));
    assert!(started.elapsed() >= std::time::Duration::from_millis(750));
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    lock.rollback().await?;
    assert!(!music_profile_for_private(pool, user).await?);

    let one_connection = PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let held = one_connection.acquire().await?;
    let started = std::time::Instant::now();
    assert!(matches!(
        set_like(&one_connection, user, track, true).await,
        Err(MusicStateError::Unavailable)
    ));
    assert!(started.elapsed() < std::time::Duration::from_secs(7));
    drop(held);
    one_connection.close().await;
    Ok(())
}

async fn borrowed_transactions(pool: &PgPool) -> Result<()> {
    let user: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('state-transaction@example.invalid','Tx','x') RETURNING id").fetch_one(pool).await?;
    let track: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,duration_sec,file_path) VALUES('Tx song','Artist','ready',10,'/synthetic/song') RETURNING id").fetch_one(pool).await?;
    let id: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let mut tx = pool.begin().await?;
    set_like_in_tx(&mut tx, user, track, true).await?;
    set_exclusion_in_tx(&mut tx, user, track, true).await?;
    assert!(record_history_in_tx(&mut tx, user, event(id, track, 5000, None)).await?);
    set_private_session_in_tx(&mut tx, user, true).await?;
    delete_history_in_tx(&mut tx, user, None).await?;
    tx.rollback().await?;
    let profile = music_profile(pool, user).await?;
    assert!(profile.likes.is_empty() && profile.exclusions.is_empty() && !profile.private_session);
    assert!(list_history(pool, user, 0).await?.is_empty());

    let mut tx = pool.begin().await?;
    set_like_in_tx(&mut tx, user, track, true).await?;
    assert!(record_history_in_tx(&mut tx, user, event(id, track, 5000, None)).await?);
    tx.commit().await?;
    assert_eq!(music_profile(pool, user).await?.likes, vec![track]);
    assert_eq!(list_history(pool, user, 0).await?.len(), 1);
    Ok(())
}

async fn music_profile_for_private(pool: &PgPool, user: Uuid) -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT private_session FROM music_preferences WHERE user_id=$1")
            .bind(user)
            .fetch_one(pool)
            .await?,
    )
}

#[tokio::test]
#[ignore = "requires API_TEST_DATABASE_URL and CREATE DATABASE privileges"]
async fn real_music_state_contract() -> Result<()> {
    let input =
        std::env::var("API_TEST_DATABASE_URL").context("API_TEST_DATABASE_URL is required")?;
    let mut url = test_url(&input)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to music-state test database"))?;
    let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(&admin)
        .await?;
    let db = format!("mint_state_{}", nonce.simple());
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    url.set_path(&db);
    let result = std::panic::AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to isolated music-state test database"))?;
        let result = async {
            migrate(&pool).await?;
            exercise(&pool).await?;
            hardening(&pool).await?;
            borrowed_transactions(&pool).await?;
            upload_privacy(&pool).await
        }
        .await;
        pool.close().await;
        result
    })
    .catch_unwind()
    .await;
    let cleanup = sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await;
    admin.close().await;
    cleanup.context("failed to drop isolated music-state database")?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
