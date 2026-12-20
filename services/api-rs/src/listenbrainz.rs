//! Copies a member's plays to their own ListenBrainz profile, once they paste their token.
//!
//! `record_history_in_tx` lists each counted play in `listenbrainz_plays`, so private sessions and
//! deleted plays are never sent. A play leaves the list when ListenBrainz has it.
use super::music_state_routes::{body, browser_authorize, checked, empty_body, private};
use super::*;
use serde_json::{json, Value};

const SERVICE: &str = "https://api.listenbrainz.org";
const TICK: Duration = Duration::from_secs(60);
const BATCH: i64 = 100;
/// Requests for one member in one round.
const ROUND: usize = 20;

#[derive(Debug, PartialEq)]
enum Failure {
    /// ListenBrainz no longer accepts the token.
    Token,
    /// Something in these plays will never be accepted.
    Plays,
    /// Busy, down or unreachable.
    Later,
}

fn client() -> Result<reqwest::Client, Failure> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Mint")
        .build()
        .map_err(|_| Failure::Later)
}

async fn answer(request: reqwest::RequestBuilder, token: &str) -> Result<Value, Failure> {
    let mut response = request
        .header(header::AUTHORIZATION, format!("Token {token}"))
        .send()
        .await
        .map_err(|_| Failure::Later)?;
    match response.status().as_u16() {
        200 => {}
        401 => return Err(Failure::Token),
        400 | 413 => return Err(Failure::Plays),
        _ => return Err(Failure::Later),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Later)? {
        if bytes.len() + chunk.len() > 65_536 {
            return Err(Failure::Later);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::Later)
}

/// The profile a token belongs to.
async fn username(service: &str, token: &str) -> Result<String, Failure> {
    let found = answer(client()?.get(format!("{service}/1/validate-token")), token).await?;
    match (found["valid"].as_bool(), found["user_name"].as_str()) {
        (Some(true), Some(name)) if !name.is_empty() => Ok(name.to_owned()),
        (Some(false), _) => Err(Failure::Token),
        _ => Err(Failure::Later),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connect {
    token: String,
}

pub(super) async fn member(AxumState(state): AxumState<State>, request: Request) -> Response {
    private(match respond(&state, request, SERVICE, spotify_admin::encryption_key()).await {
        Ok(account) => Json(account).into_response(),
        Err(response) => response,
    })
}

async fn respond(state: &State, request: Request, service: &str, key: Result<[u8; 32], ()>) -> Result<Value, Response> {
    let session = browser_authorize(state, request.headers(), request.method()).await?;
    let user = session.user_id;
    match *request.method() {
        Method::GET => empty_body(state, &session, request).await?,
        Method::DELETE => {
            empty_body(state, &session, request).await?;
            checked(state, &session, async {
                sqlx::query("DELETE FROM listenbrainz_accounts WHERE user_id=$1")
                    .bind(user).execute(&state.db).await.map_err(|_| unavailable())
            }).await?;
        }
        _ => {
            let Connect { token } = body(state, &session, request).await?;
            let token = token.trim();
            let wrong = || error(StatusCode::BAD_REQUEST, "ListenBrainz doesn’t know that token. Copy it again.");
            if token.is_empty() || token.len() > 200 || !token.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(wrong());
            }
            let key = key
                .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "ListenBrainz can’t be connected on this server."))?;
            checked(state, &session, async {
                let name = username(service, token).await.map_err(|failure| match failure {
                    Failure::Token => wrong(),
                    _ => error(StatusCode::BAD_GATEWAY, "ListenBrainz isn’t answering. Try again later."),
                })?;
                let secret = spotify_admin::encrypt_secret(&key, token).map_err(|_| unavailable())?;
                connect(&state.db, user, &name, &secret).await.map_err(|_| unavailable())
            }).await?;
        }
    }
    checked(state, &session, async {
        let account: Option<(String, bool)> = sqlx::query_as("SELECT username,refused FROM listenbrainz_accounts WHERE user_id=$1")
            .bind(user).fetch_optional(&state.db).await.map_err(|_| unavailable())?;
        let (username, refused) = account.map_or((None, false), |(name, refused)| (Some(name), refused));
        Ok(json!({"username": username, "refused": refused}))
    }).await
}

async fn connect(db: &PgPool, user: Uuid, username: &str, token_enc: &str) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    // Plays waiting for another profile don't belong on this one.
    sqlx::query("DELETE FROM listenbrainz_accounts WHERE user_id=$1 AND username<>$2")
        .bind(user).bind(username).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO listenbrainz_accounts(user_id,username,token_enc) VALUES($1,$2,$3) ON CONFLICT(user_id) DO UPDATE SET token_enc=excluded.token_enc,refused=false,failures=0,retry_at=NULL")
        .bind(user).bind(username).bind(token_enc).execute(&mut *tx).await?;
    tx.commit().await
}

pub(super) fn spawn(state: State) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(TICK).await;
            if let Ok(key) = spotify_admin::encryption_key() {
                let _ = round(&state.db, &key, SERVICE).await;
            }
        }
    });
}

/// Sends what is waiting, for everyone who is due.
async fn round(db: &PgPool, key: &[u8; 32], service: &str) -> Result<(), sqlx::Error> {
    let due: Vec<(Uuid, String)> = sqlx::query_as("SELECT user_id,token_enc FROM listenbrainz_accounts a WHERE NOT refused AND (retry_at IS NULL OR retry_at<=now()) AND EXISTS(SELECT 1 FROM listenbrainz_plays p WHERE p.user_id=a.user_id) ORDER BY retry_at NULLS FIRST LIMIT 200")
        .fetch_all(db).await?;
    for (user, token_enc) in due {
        let sent = match spotify_admin::decrypt_secret(key, &token_enc) {
            Ok(token) => send(db, user, &token, service).await?,
            // The server's key changed, so only a new token helps.
            Err(()) => Err(Failure::Token),
        };
        // Matching the token leaves an account alone that was reconnected meanwhile.
        match sent {
            Ok(()) => sqlx::query("UPDATE listenbrainz_accounts SET failures=0,retry_at=NULL WHERE user_id=$1 AND token_enc=$2 AND failures>0"),
            Err(Failure::Token) => sqlx::query("UPDATE listenbrainz_accounts SET refused=true WHERE user_id=$1 AND token_enc=$2"),
            // One minute, then two, up to about eight hours.
            Err(_) => sqlx::query("UPDATE listenbrainz_accounts SET failures=least(failures+1,9),retry_at=now()+make_interval(mins=>(2^failures)::int) WHERE user_id=$1 AND token_enc=$2"),
        }.bind(user).bind(&token_enc).execute(db).await?;
    }
    Ok(())
}

async fn send(db: &PgPool, user: Uuid, token: &str, service: &str) -> Result<Result<(), Failure>, sqlx::Error> {
    let client = match client() {
        Ok(client) => client,
        Err(failure) => return Ok(Err(failure)),
    };
    let mut size = BATCH;
    for _ in 0..ROUND {
        let rows = sqlx::query("SELECT p.event_id,p.listened_at,t.title,t.artist,t.album,coalesce(t.duration_sec,t.existing_duration_sec) AS seconds FROM listenbrainz_plays p JOIN music_history h ON h.id=p.event_id JOIN tracks t ON t.id=h.track_id WHERE p.user_id=$1 ORDER BY p.listened_at,p.event_id LIMIT $2")
            .bind(user).bind(size).fetch_all(db).await?;
        if rows.is_empty() {
            break;
        }
        let (ids, plays): (Vec<Uuid>, Vec<Value>) = rows.iter().map(play).collect::<Result<Vec<_>, _>>()?.into_iter().unzip();
        let body = json!({"listen_type": if plays.len() == 1 { "single" } else { "import" }, "payload": plays});
        let request = client.post(format!("{service}/1/submit-listens"))
            .header(header::CONTENT_TYPE, "application/json").body(body.to_string());
        match answer(request, token).await {
            // ListenBrainz refuses all for one bad play, so halve until that one is alone and drop it.
            Err(Failure::Plays) if ids.len() > 1 => {
                size = ids.len() as i64 / 2;
                continue;
            }
            Ok(_) | Err(Failure::Plays) => {}
            Err(failure) => return Ok(Err(failure)),
        }
        sqlx::query("DELETE FROM listenbrainz_plays WHERE event_id=ANY($1)").bind(&ids).execute(db).await?;
        size = BATCH;
    }
    Ok(Ok(()))
}

fn play(row: &sqlx::postgres::PgRow) -> Result<(Uuid, Value), sqlx::Error> {
    let mut song = json!({
        "track_name": row.try_get::<String, _>("title")?,
        "artist_name": row.try_get::<String, _>("artist")?,
        "additional_info": {"media_player": "Mint", "submission_client": "Mint"},
    });
    if let Some(album) = row.try_get::<Option<String>, _>("album")?.filter(|album| !album.trim().is_empty()) {
        song["release_name"] = json!(album);
    }
    if let Some(seconds) = row.try_get::<Option<i32>, _>("seconds")?.filter(|seconds| *seconds > 0) {
        song["additional_info"]["duration"] = json!(seconds);
    }
    let at: DateTime<Utc> = row.try_get("listened_at")?;
    Ok((row.try_get("event_id")?, json!({"listened_at": at.timestamp(), "track_metadata": song})))
}

#[cfg(test)]
#[path = "listenbrainz_tests.rs"]
mod tests;
