//! Explicit member-owned requests for a verified catalog occurrence.
use super::*;
use mint_pipeline_index::acquisition::{enqueue_in, EnqueueResult};
use serde_json::json;
use sqlx::{Postgres, Transaction};

const AUTH: &str = "Approved membership required.";
const UNAVAILABLE: &str = "Acquisition requests are unavailable.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selector {
    release_group_id: Uuid,
    release_id: Uuid,
    generation: String,
    offset: usize,
    medium_id: Uuid,
    track_id: Uuid,
    recording_id: Uuid,
}

struct Verified {
    selector: Selector,
    artist_id: Uuid,
    title: String,
    artist: String,
    album: String,
    duration_ms: i32,
}

fn verified(selector: Selector, album: browser_catalog_search::Album) -> Result<Verified, ()> {
    let track = album.tracks.first().ok_or(())?;
    let artist_id = track
        .track_artist_id
        .as_deref()
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or(())?;
    let duration = track
        .duration_ms
        .filter(|d| (500..=3_600_000).contains(d))
        .ok_or(())? as i32;
    let title = track.title.trim();
    let artist = track.artist.trim();
    let album_title = album.release_title.as_deref().unwrap_or("").trim();
    if album.release_id.as_deref() != Some(selector.release_id.to_string().as_str())
        || track.medium_id.as_deref() != Some(selector.medium_id.to_string().as_str())
        || track.track_id.as_deref() != Some(selector.track_id.to_string().as_str())
        || track.provider_id != selector.recording_id.to_string()
        || track.track_artist_identity_status.as_deref() != Some("verified")
        || track.is_pregap != Some(false)
        || track.is_data_track != Some(false)
        || title.is_empty()
        || artist.is_empty()
        || album_title.is_empty()
        || [title, artist, album_title]
            .iter()
            .any(|s| s.chars().any(char::is_control))
        || artist_id.is_nil()
    {
        return Err(());
    }
    Ok(Verified {
        selector,
        artist_id,
        title: title.to_owned(),
        artist: artist.to_owned(),
        album: album_title.to_owned(),
        duration_ms: duration,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Accepted {
    track_id: Uuid,
    stage: String,
    needs_queue: bool,
}

enum AdmissionError {
    Conflict,
    Storage,
}
impl From<sqlx::Error> for AdmissionError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}
fn admission_error(e: AdmissionError) -> Response {
    match e {
        AdmissionError::Conflict => error(
            StatusCode::CONFLICT,
            "The selected occurrence requires review.",
        ),
        AdmissionError::Storage => error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
    }
}

async fn admit(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    v: Verified,
) -> Result<Accepted, AdmissionError> {
    let s = &v.selector;
    let recording = s.recording_id.to_string();
    let group = s.release_group_id.to_string();
    let artist = v.artist_id.to_string();
    let key = format!("musicbrainz:global:recording:{recording}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('mint-fs-library-index',783))")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,974123))")
        .bind(&recording)
        .execute(&mut **tx)
        .await?;
    let rows = sqlx::query(&format!(
        "SELECT t.id,t.stage::text AS stage,t.mb_recording_id,t.mb_release_group_id,t.mb_artist_id,
         t.title,t.artist,t.album,t.duration_sec,t.file_path,t.youtube_video_id,t.remote_at,t.source_choices,
         {} AS accessible
         FROM tracks t WHERE lower(t.mb_recording_id)=$1 OR t.catalog_song_key=$2 ORDER BY t.id FOR UPDATE OF t",
        local_track::upload_access("$3")
    ))
    .bind(&recording)
    .bind(&key)
    .bind(user)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() > 1 {
        return Err(AdmissionError::Conflict);
    }
    let seconds = (v.duration_ms + 500) / 1000;
    let (id, mut stage) = if let Some(row) = rows.first() {
        if !row.try_get::<bool, _>("accessible")? {
            return Err(AdmissionError::Conflict);
        }
        let matches = row
            .try_get::<Option<String>, _>("mb_recording_id")?
            .as_deref()
            .is_some_and(|x| x.eq_ignore_ascii_case(&recording))
            && row
                .try_get::<Option<String>, _>("mb_release_group_id")?
                .as_deref()
                .is_some_and(|x| x.eq_ignore_ascii_case(&group))
            && row
                .try_get::<Option<String>, _>("mb_artist_id")?
                .as_deref()
                .is_some_and(|x| x.eq_ignore_ascii_case(&artist))
            && row.try_get::<String, _>("title")? == v.title
            && row.try_get::<String, _>("artist")? == v.artist
            && row.try_get::<Option<String>, _>("album")?.as_deref() == Some(&v.album)
            && row.try_get::<Option<i32>, _>("duration_sec")? == Some(seconds);
        let id: Uuid = row.try_get("id")?;
        let stage: String = row.try_get("stage")?;
        let job: Option<String> =
            sqlx::query_scalar("SELECT state FROM acquisition_jobs WHERE track_id=$1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?;
        if !matches
            || !matches!(stage.as_str(), "ready" | "analyzing" | "queued" | "failed")
            || (stage == "failed"
                && job
                    .as_deref()
                    .is_some_and(|j| matches!(j, "queued" | "running")))
            || (!matches!(stage.as_str(), "ready" | "analyzing")
                && (row.try_get::<Option<String>, _>("file_path")?.is_some()
                    || row
                        .try_get::<Option<String>, _>("youtube_video_id")?
                        .is_some()
                    || row
                        .try_get::<Option<DateTime<Utc>>, _>("remote_at")?
                        .is_some()
                    || row
                        .try_get::<Option<serde_json::Value>, _>("source_choices")?
                        .is_some()))
        {
            return Err(AdmissionError::Conflict);
        }
        (id, stage)
    } else {
        let id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tracks(title,artist,album,duration_sec,mb_recording_id,mb_release_group_id,mb_artist_id,catalog_song_key,stage,detail)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,'queued','Requested from verified catalog') RETURNING id"
        ).bind(&v.title).bind(&v.artist).bind(&v.album).bind(seconds).bind(&recording)
            .bind(&group).bind(&artist).bind(&key).fetch_one(&mut **tx).await?;
        (id, "queued".to_owned())
    };
    if stage == "failed" {
        sqlx::query("UPDATE tracks SET stage='queued',progress=0,error=NULL,detail='Requested from verified catalog',updated_at=now() WHERE id=$1")
            .bind(id).execute(&mut **tx).await?;
        stage = "queued".to_owned();
    }
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'request') ON CONFLICT DO NOTHING")
        .bind(user).bind(id).execute(&mut **tx).await?;
    sqlx::query(
        "INSERT INTO acquisition_requests(user_id,track_id,generation,release_group_id,release_id,medium_id,occurrence_id,recording_id,artist_id,occurrence_offset,duration_ms)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT DO NOTHING"
    ).bind(user).bind(id).bind(&s.generation).bind(s.release_group_id).bind(s.release_id)
        .bind(s.medium_id).bind(s.track_id).bind(s.recording_id).bind(v.artist_id)
        .bind(s.offset as i32).bind(v.duration_ms).execute(&mut **tx).await?;
    let result = enqueue_in(tx, &id.to_string(), &user.to_string())
        .await
        .map_err(|_| AdmissionError::Storage)?;
    if result == EnqueueResult::Unauthorized {
        return Err(AdmissionError::Conflict);
    }
    Ok(Accepted {
        track_id: id,
        stage,
        needs_queue: result == EnqueueResult::Queued,
    })
}

pub(super) fn enabled() -> bool {
    std::env::var("MINT_ACQUISITION_SOURCE").ok().as_deref() == Some("lidarr")
        && std::env::var("MINT_ACQUISITION_AUTHORIZED").ok().as_deref() == Some("true")
        && std::env::var("MINTD_ROLES")
            .ok()
            .is_some_and(|s| s.split(',').any(|role| role.trim() == "acquisition"))
}

pub(super) async fn post(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match browser_session(&state, request.headers(), AUTH).await {
        Ok(s) => s,
        Err(r) => return r,
    };
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    if !matches!((origins.next(),origins.next()), (Some(v),None) if v.to_str().ok().is_some_and(|v| state.browser_origins.iter().any(|o| o == v)))
    {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }

    if !enabled() {
        return error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE);
    }
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return error(StatusCode::BAD_REQUEST, "Send a JSON request.");
    }
    match checked_playback_operation(
        &state,
        &session,
        limit(
            &state,
            &format!("acquisition-request:{}", session.user_id),
            30,
            600,
        ),
        |_| error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
        AUTH,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::TOO_MANY_REQUESTS, "Too many requests."),
        Err(r) => return r,
    }
    let bytes = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 2048)).await {
        Ok(Ok(bytes)) => bytes,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid request."),
    };
    let selector: Selector = match serde_json::from_slice(&bytes) {
        Ok(s) => s,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid request."),
    };
    if [
        selector.release_group_id,
        selector.release_id,
        selector.medium_id,
        selector.track_id,
        selector.recording_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || selector.offset >= 1000
        || selector.generation.len() != 64
        || !selector
            .generation
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return error(StatusCode::BAD_REQUEST, "Invalid request.");
    }
    let key = format!("musicbrainz:global:album:{}", selector.release_group_id);
    let album = match checked_playback_operation(
        &state,
        &session,
        browser_catalog_search::hydrate_pinned(&key, &selector.generation, selector.offset),
        |status| {
            if status == StatusCode::CONFLICT {
                error(status, "Album snapshot changed.")
            } else {
                error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE)
            }
        },
        AUTH,
    )
    .await
    {
        Ok(album) => album,
        Err(r) => return r,
    };
    let verified = match verified(selector, album) {
        Ok(v) => v,
        Err(()) => {
            return error(
                StatusCode::CONFLICT,
                "The selected occurrence requires review.",
            )
        }
    };
    let user = session.user_id;
    match guarded_playback_mutation(
        &state,
        &session,
        IO_TIMEOUT,
        Some("4s"),
        move |tx| Box::pin(async move { admit(tx, user, verified).await }),
        admission_error,
    )
    .await
    {
        Ok(result) => Json(json!(result)).into_response(),
        Err(r) => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use sqlx::postgres::PgConnectOptions;
    use std::str::FromStr;
    use tower::ServiceExt;

    fn selector() -> Selector {
        serde_json::from_value(json!({
            "releaseGroupId":"10000000-0000-4000-8000-000000000001",
            "releaseId":"20000000-0000-4000-8000-000000000002",
            "generation":"a".repeat(64), "offset":0,
            "mediumId":"30000000-0000-4000-8000-000000000003",
            "trackId":"40000000-0000-4000-8000-000000000004",
            "recordingId":"50000000-0000-4000-8000-000000000005"
        }))
        .unwrap()
    }

    fn album() -> browser_catalog_search::Album {
        serde_json::from_value(json!({
            "key":"musicbrainz:global:album:10000000-0000-4000-8000-000000000001",
            "source":"musicbrainz","title":"Album","artist":"Artist","status":"complete",
            "generation":"a".repeat(64),"release_id":"20000000-0000-4000-8000-000000000002",
            "release_title":"Album", "artist_identity_status":"missing",
            "album_revision":"1","media_count":1,"occurrence_count":1,"offset":0,
            "tracks":[{
                "source":"musicbrainz","provider_id":"50000000-0000-4000-8000-000000000005",
                "title":"Song","artist":"Artist","duration_ms":100000,
                "medium_id":"30000000-0000-4000-8000-000000000003",
                "track_id":"40000000-0000-4000-8000-000000000004",
                "track_artist_id":"60000000-0000-4000-8000-000000000006",
                "track_artist_identity_status":"verified","is_pregap":false,"is_data_track":false
            }]
        }))
        .unwrap()
    }

    #[test]
    fn verifies_exact_occurrence_and_rejects_untrusted_identity() {
        assert!(verified(selector(), album()).is_ok());
        let mut a = album();
        a.tracks[0].track_id = Some("aaaaaaaa-0000-4000-8000-000000000004".into());
        assert!(verified(selector(), a).is_err());
        let mut a = album();
        a.tracks[0].track_artist_identity_status = Some("ambiguous".into());
        assert!(verified(selector(), a).is_err());
        let mut a = album();
        a.tracks[0].is_pregap = Some(true);
        assert!(verified(selector(), a).is_err());
        let mut a = album();
        a.tracks[0].duration_ms = None;
        assert!(verified(selector(), a).is_err());
        let mut a = album();
        a.release_title = None;
        assert!(verified(selector(), a).is_err());
    }

    #[tokio::test]
    #[ignore = "requires isolated loopback PostgreSQL and CREATE DATABASE privileges"]
    async fn transactional_admission() -> anyhow::Result<()> {
        let url = std::env::var("ACQUISITION_API_TEST_URL")?;
        let parsed = url::Url::parse(&url)?;
        anyhow::ensure!(
            matches!(parsed.host_str(), Some("127.0.0.1" | "::1"))
                && parsed.path() == "/postgres"
                && parsed.password().is_none()
        );
        let password =
            std::fs::read_to_string(std::env::var("ACQUISITION_API_TEST_PASSWORD_FILE")?)?;
        let options =
            PgConnectOptions::from_str(&url)?.password(password.trim_end_matches(['\r', '\n']));
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await?;
        let name = format!(
            "mint_acq_api_{}_{:016x}",
            std::process::id(),
            rand::random::<u64>()
        );
        sqlx::query(&format!("CREATE DATABASE \"{name}\" TEMPLATE template0"))
            .execute(&admin)
            .await?;
        let outcome = std::panic::AssertUnwindSafe(async {
            let pool = PgPoolOptions::new()
                .max_connections(5)
                .connect_with(options.database(&name))
                .await?;
            let result = exercise_admission(&pool).await;
            pool.close().await;
            result
        })
        .catch_unwind()
        .await;
        sqlx::query(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
            .execute(&admin)
            .await?;
        admin.close().await;
        match outcome {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    async fn exercise_admission(pool: &PgPool) -> anyhow::Result<()> {
        mint_bootstrap::migrate(pool).await?;
        let a = Uuid::parse_str("aaaaaaaa-0000-4000-8000-000000000001")?;
        let b = Uuid::parse_str("bbbbbbbb-0000-4000-8000-000000000002")?;
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,approved_at) VALUES($1,'first@example.test','First','fixture','active',now()),($2,'second@example.test','Second','fixture','active',now())")
            .bind(a)
            .bind(b)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
            .bind(hash("test-cookie"))
            .bind(a)
            .execute(pool)
            .await?;
        let state = State {
            db: pool.clone(),
            redis: redis::Client::open("redis://127.0.0.1/")?,
            media: Endpoint::from_static("http://127.0.0.1:50051").connect_lazy(),
            music_dir: "/music".into(),
            acquired_dir: None,
            browser_origins: Arc::new(vec!["https://allowed.example".into()]),
            password_slots: Arc::new(Semaphore::new(1)),
            login_slots: Arc::new(Semaphore::new(1)),
            stream_slots: Arc::new(Semaphore::new(1)),
            artwork_slots: Arc::new(Semaphore::new(1)),
            dummy_hash: Arc::new(String::new()),
            browser_audio: false,
            browser_queue: false,
            browser_auth: false,
            browser_auth_policy: browser_auth::BrowserAuthPolicy::default(),
            public_library: false,
            trust_proxy: false,
            programs: Default::default(),
            stem: None,
            links: Default::default(),
        };
        let app = router(state);
        let request = |cookie: Option<&str>, origin: &str| {
            let mut builder = Request::builder()
                .method(Method::POST)
                .uri("/api/music/acquisition/requests")
                .header(header::ORIGIN, origin);
            if let Some(value) = cookie {
                builder = builder.header(header::COOKIE, value);
            }
            builder.body(Body::empty()).unwrap()
        };
        let anonymous = app
            .clone()
            .oneshot(request(None, "https://allowed.example"))
            .await?;
        anyhow::ensure!(anonymous.status() == StatusCode::UNAUTHORIZED);
        let forbidden = app
            .clone()
            .oneshot(request(
                Some("mint_session=test-cookie"),
                "https://evil.example",
            ))
            .await?;
        anyhow::ensure!(forbidden.status() == StatusCode::FORBIDDEN);
        anyhow::ensure!(forbidden
            .headers()
            .get(header::CACHE_CONTROL)
            .is_some_and(|v| v == "private, no-store"));
        sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
            .bind(a)
            .execute(pool)
            .await?;
        let disabled = app
            .oneshot(request(
                Some("mint_session=test-cookie"),
                "https://allowed.example",
            ))
            .await?;
        anyhow::ensure!(disabled.status() == StatusCode::UNAUTHORIZED);
        sqlx::query("UPDATE users SET status='active' WHERE id=$1")
            .bind(a)
            .execute(pool)
            .await?;
        async fn run(pool: &PgPool, user: Uuid) -> Result<Accepted, AdmissionError> {
            let mut tx = pool.begin().await?;
            let result = admit(&mut tx, user, verified(selector(), album()).unwrap()).await?;
            tx.commit().await?;
            Ok(result)
        }
        let (first, second) = tokio::join!(run(pool, a), run(pool, b));
        let first = first.map_err(|_| anyhow::anyhow!("first admission failed"))?;
        let second = second.map_err(|_| anyhow::anyhow!("second admission failed"))?;
        anyhow::ensure!(
            first.track_id == second.track_id && first.needs_queue != second.needs_queue
        );
        let counts: (i64, i64, i64, i64) = sqlx::query_as(
                "SELECT (SELECT count(*) FROM tracks),(SELECT count(*) FROM user_tracks),
                        (SELECT count(*) FROM acquisition_requests),(SELECT count(*) FROM acquisition_jobs)"
            ).fetch_one(pool).await?;
        anyhow::ensure!(counts == (1, 2, 2, 1));
        let duplicate = run(pool, a)
            .await
            .map_err(|_| anyhow::anyhow!("retry failed"))?;
        anyhow::ensure!(!duplicate.needs_queue);
        sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
            .bind(a)
            .execute(pool)
            .await?;
        let mut other = selector();
        other.recording_id = Uuid::parse_str("55555555-0000-4000-8000-000000000005")?;
        let mut other_album = album();
        other_album.tracks[0].provider_id = other.recording_id.to_string();
        let mut tx = pool.begin().await?;
        anyhow::ensure!(matches!(
            admit(&mut tx, a, verified(other, other_album).unwrap()).await,
            Err(AdmissionError::Conflict)
        ));
        tx.rollback().await?;
        let track_count: i64 = sqlx::query_scalar("SELECT count(*) FROM tracks")
            .fetch_one(pool)
            .await?;
        anyhow::ensure!(track_count == 1);
        sqlx::query("UPDATE users SET status='active' WHERE id=$1")
            .bind(a)
            .execute(pool)
            .await?;
        let mut tx = pool.begin().await?;
        let mut conflict = verified(selector(), album()).unwrap();
        conflict.artist_id = Uuid::parse_str("77777777-0000-4000-8000-000000000007")?;
        anyhow::ensure!(matches!(
            admit(&mut tx, a, conflict).await,
            Err(AdmissionError::Conflict)
        ));
        tx.rollback().await?;
        sqlx::query("UPDATE tracks SET stage='failed',youtube_video_id='pinned' WHERE id=$1")
            .bind(first.track_id)
            .execute(pool)
            .await?;
        sqlx::query("UPDATE acquisition_jobs SET state='failed' WHERE track_id=$1")
            .bind(first.track_id)
            .execute(pool)
            .await?;
        let mut tx = pool.begin().await?;
        anyhow::ensure!(matches!(
            admit(&mut tx, a, verified(selector(), album()).unwrap()).await,
            Err(AdmissionError::Conflict)
        ));
        tx.rollback().await?;
        let pinned: (String, String) =
            sqlx::query_as("SELECT stage::text,youtube_video_id FROM tracks WHERE id=$1")
                .bind(first.track_id)
                .fetch_one(pool)
                .await?;
        anyhow::ensure!(pinned == ("failed".into(), "pinned".into()));

        let mut private_selector = selector();
        private_selector.recording_id = Uuid::parse_str("55555555-0000-4000-8000-000000000005")?;
        let mut private_album = album();
        private_album.tracks[0].provider_id = private_selector.recording_id.to_string();
        let upload: Uuid = sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,album,duration_sec,mb_recording_id,mb_release_group_id,mb_artist_id,stage,source)
             VALUES('Song','Artist','Album',100,$1,$2,$3,'ready','upload') RETURNING id",
        )
        .bind(private_selector.recording_id.to_string())
        .bind(private_selector.release_group_id.to_string())
        .bind("60000000-0000-4000-8000-000000000006")
        .fetch_one(pool)
        .await?;
        let import_id = Uuid::parse_str("cccccccc-0000-4000-8000-000000000003")?;
        sqlx::query("INSERT INTO spotify_imports(id,user_id,status) VALUES($1,$2,'done')")
            .bind(import_id)
            .bind(a)
            .execute(pool)
            .await?;
        sqlx::query(
            "WITH source AS (
                INSERT INTO spotify_import_sources(import_id,kind,provider_id,title)
                VALUES ($1,'liked','fixture','Liked songs') RETURNING id
             )
             INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,status,user_track_id)
             SELECT $1,id,0,'song','Song','[\"Artist\"]','imported',$2 FROM source",
        )
            .bind(import_id)
            .bind(upload)
            .execute(pool)
            .await?;
        let mut tx = pool.begin().await?;
        anyhow::ensure!(matches!(
            admit(
                &mut tx,
                b,
                verified(private_selector, private_album).unwrap()
            )
            .await,
            Err(AdmissionError::Conflict)
        ));
        tx.rollback().await?;
        let associations: i64 =
            sqlx::query_scalar("SELECT count(*) FROM user_tracks WHERE track_id=$1 AND user_id=$2")
                .bind(upload)
                .bind(b)
                .fetch_one(pool)
                .await?;
        anyhow::ensure!(associations == 0);

        let mut own_selector = selector();
        own_selector.recording_id = Uuid::parse_str("55555555-0000-4000-8000-000000000005")?;
        let mut own_album = album();
        own_album.tracks[0].provider_id = own_selector.recording_id.to_string();
        let mut tx = pool.begin().await?;
        let own = admit(&mut tx, a, verified(own_selector, own_album).unwrap())
            .await
            .map_err(|_| anyhow::anyhow!("owner admission failed"))?;
        tx.commit().await?;
        anyhow::ensure!(own.track_id == upload && !own.needs_queue);

        sqlx::query("UPDATE tracks SET mb_recording_id=NULL,catalog_song_key=$2 WHERE id=$1")
            .bind(upload)
            .bind("musicbrainz:global:recording:55555555-0000-4000-8000-000000000005")
            .execute(pool)
            .await?;
        let mut key_selector = selector();
        key_selector.recording_id = Uuid::parse_str("55555555-0000-4000-8000-000000000005")?;
        let mut key_album = album();
        key_album.tracks[0].provider_id = key_selector.recording_id.to_string();
        let mut tx = pool.begin().await?;
        anyhow::ensure!(matches!(
            admit(&mut tx, b, verified(key_selector, key_album).unwrap()).await,
            Err(AdmissionError::Conflict)
        ));
        tx.rollback().await?;
        Ok(())
    }
}
