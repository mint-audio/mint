use super::*;
use crate::{
    analysis_read::tests::{isolated_database, state, uuid},
    music_state::{delete_history, record_history, set_private_session, HistoryInput},
};
use std::sync::Mutex;

/// Stands in for ListenBrainz: knows one token and refuses songs called "Bad".
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<(Option<u16>, Vec<String>)>>);

impl Fake {
    fn fail(&self, status: Option<u16>) {
        self.0.lock().unwrap().0 = status;
    }
    fn heard(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().1)
    }
}

async fn submit(AxumState(fake): AxumState<Fake>, headers: HeaderMap, Json(sent): Json<Value>) -> StatusCode {
    let mut state = fake.0.lock().unwrap();
    if let Some(status) = state.0 {
        return StatusCode::from_u16(status).unwrap();
    }
    if headers[header::AUTHORIZATION] != "Token good" {
        return StatusCode::UNAUTHORIZED;
    }
    let plays = sent["payload"].as_array().unwrap();
    assert_eq!(sent["listen_type"], if plays.len() == 1 { "single" } else { "import" });
    if plays.iter().any(|play| play["track_metadata"]["track_name"] == "Bad") {
        return StatusCode::BAD_REQUEST;
    }
    for play in plays {
        assert!(play["listened_at"].as_i64().unwrap() > 1_600_000_000);
        assert_eq!(play["track_metadata"]["artist_name"], "Artist");
        assert_eq!(play["track_metadata"]["additional_info"]["duration"], 100);
        state.1.push(play["track_metadata"]["track_name"].as_str().unwrap().to_owned());
    }
    StatusCode::OK
}

async fn validate(headers: HeaderMap) -> Json<Value> {
    Json(if headers[header::AUTHORIZATION] == "Token good" {
        json!({"code": 200, "valid": true, "user_name": "ada"})
    } else {
        json!({"code": 200, "valid": false, "message": "Token invalid."})
    })
}

async fn fake() -> (Fake, String) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/1/validate-token", get(validate))
        .route("/1/submit-listens", axum::routing::post(|state, headers, body| async {
            (submit(state, headers, body).await, Json(json!({"status": "ok"})))
        }))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, address)
}

#[tokio::test]
async fn a_token_names_its_profile_and_a_refusal_is_not_an_outage() {
    let (_fake, address) = fake().await;
    assert_eq!(username(&address, "good").await, Ok("ada".into()));
    assert_eq!(username(&address, "old").await, Err(Failure::Token));
    assert_eq!(username("http://127.0.0.1:9", "good").await, Err(Failure::Later));
}

#[tokio::test]
async fn counted_plays_arrive_once_and_wait_out_an_outage() -> anyhow::Result<()> {
    let (_scratch, _postgres, db) = isolated_database().await?;
    let (fake, address) = fake().await;
    let key = [7; 32];
    let user = uuid(1);
    sqlx::query("INSERT INTO users(id,email,name,password_hash) VALUES($1,'listener@example.invalid','Listener','x')")
        .bind(user).execute(&db).await?;
    for (n, title) in [(1, "One"), (2, "Two"), (3, "Bad"), (4, "Four")] {
        sqlx::query("INSERT INTO tracks(id,title,artist,stage,duration_sec,file_path) VALUES($1,$2,'Artist','ready',100,'/synthetic/song')")
            .bind(uuid(n)).bind(title).execute(&db).await?;
    }
    let mut event = 100;
    let mut play = |track: u128, listened_ms: i64| {
        event += 1;
        let started = Utc::now();
        record_history(&db, user, HistoryInput {
            event_id: uuid(event), track_id: uuid(track), listened_ms, completed: false, started_at: Some(started),
        })
    };
    let waiting = || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM listenbrainz_plays").fetch_one(&db);
    let due = || sqlx::query("UPDATE listenbrainz_accounts SET retry_at=NULL").execute(&db);

    assert!(play(1, 90_000).await?);
    assert_eq!(waiting().await?, 0, "nothing is listed before connecting");
    connect(&db, user, "ada", &spotify_admin::encrypt_secret(&key, "good").unwrap()).await?;

    play(1, 50_000).await?;
    play(1, 49_000).await?;
    play(3, 90_000).await?;
    play(2, 90_000).await?;
    play(4, 90_000).await?;
    assert_eq!(waiting().await?, 4, "half a song counts, less doesn't");

    fake.fail(Some(503));
    round(&db, &key, &address).await?;
    fake.fail(None);
    round(&db, &key, &address).await?;
    assert_eq!((fake.heard().len(), waiting().await?), (0, 4), "it waits before trying again");
    due().await?;
    round(&db, &key, &address).await?;
    assert_eq!(fake.heard(), ["One", "Two", "Four"]);
    assert_eq!(waiting().await?, 0);
    let (failures, refused): (i32, bool) = sqlx::query_as("SELECT failures,refused FROM listenbrainz_accounts").fetch_one(&db).await?;
    assert_eq!((failures, refused), (0, false));

    play(1, 90_000).await?;
    delete_history(&db, user, None).await?;
    set_private_session(&db, user, true).await?;
    assert!(!play(1, 90_000).await?);
    set_private_session(&db, user, false).await?;
    assert_eq!(waiting().await?, 0, "deleted and private plays are never sent");

    play(2, 90_000).await?;
    fake.fail(Some(401));
    round(&db, &key, &address).await?;
    play(1, 90_000).await?;
    fake.fail(None);
    round(&db, &key, &address).await?;
    assert_eq!((fake.heard().len(), waiting().await?), (0, 1), "a refused token stops sending");
    connect(&db, user, "ada", &spotify_admin::encrypt_secret(&key, "good").unwrap()).await?;
    round(&db, &key, &address).await?;
    assert_eq!(fake.heard(), ["Two"], "connecting again sends what was waiting");

    play(1, 90_000).await?;
    connect(&db, user, "someone else", &spotify_admin::encrypt_secret(&key, "good").unwrap()).await?;
    assert_eq!(waiting().await?, 0, "another profile starts empty");
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn a_member_connects_and_disconnects_only_their_own_profile() -> anyhow::Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let (_fake, address) = fake().await;
    let state = state(db.clone(), &scratch.0);
    for (n, name) in [(1, "ada"), (2, "bob")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Listener','x','active','user')")
            .bind(uuid(n)).bind(format!("{name}@example.invalid")).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(name)).bind(uuid(n)).execute(&db).await?;
    }
    let call = |who: &str, method: &str, body: &str| {
        let request = Request::builder().method(method).uri("/api/music/listenbrainz")
            .header("cookie", format!("mint_session={who}")).header("origin", "https://allowed.example")
            .header("content-type", "application/json").body(axum::body::Body::from(body.to_owned())).unwrap();
        let (state, address) = (state.clone(), address.clone());
        async move { respond(&state, request, &address, Ok([7; 32])).await.map_err(|response| response.status().as_u16()) }
    };
    let none = json!({"username": null, "refused": false});
    let ada = json!({"username": "ada", "refused": false});
    assert_eq!(call("nobody", "GET", "").await, Err(401));
    assert_eq!(call("ada", "GET", "").await, Ok(none.clone()));
    for bad in [r#"{"token":"old"}"#, r#"{"token":" "}"#, r#"{"token":"a b"}"#, "{}"] {
        assert_eq!(call("ada", "PUT", bad).await, Err(400), "{bad}");
    }
    assert_eq!(call("ada", "PUT", r#"{"token":" good "}"#).await, Ok(ada.clone()));
    let saved: String = sqlx::query_scalar("SELECT token_enc FROM listenbrainz_accounts").fetch_one(&db).await?;
    assert!(!saved.contains("good"));
    assert_eq!(call("bob", "DELETE", "").await, Ok(none.clone()));
    assert_eq!(call("ada", "GET", "").await, Ok(ada));
    assert_eq!(call("ada", "DELETE", "").await, Ok(none));
    db.close().await;
    Ok(())
}
