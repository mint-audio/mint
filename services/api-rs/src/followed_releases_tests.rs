use super::*;
use crate::analysis_read::tests::{isolated_database, serve, state, uuid};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const ARTIST: &str = "UCaaaaaaaaaaaaaaaaaaaaaa";

fn album(id: &str, kind: &str, year: &str) -> Value {
    json!({"source":"ytmusic","kind":"album","provider_id":id,"title":id,"artist":null,
        "album":null,"year":year,"album_type":kind,"thumbnail_url":null})
}

async fn catalog(items: Arc<Mutex<Vec<Value>>>) -> (url::Url, tokio::task::JoinHandle<()>) {
    let page = items.clone();
    let app = axum::Router::new()
        .route(
            "/v1/ytmusic/artists/{id}/releases",
            axum::routing::get(move || {
                let known = !page.lock().unwrap().is_empty();
                async move {
                    if !known {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    Json(json!({"source":"ytmusic","browse_id":ARTIST,"name":"Fixture","complete":true,
                        "items":[album("MPREb_deep", "single", &Utc::now().year().to_string())]}))
                    .into_response()
                }
            }),
        )
        .route(
        "/v1/ytmusic/artists/{id}",
        axum::routing::get(move |Path(id): Path<String>| {
            let items = items.clone();
            async move {
                if id != ARTIST {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                Json(json!({"source":"ytmusic","browse_id":ARTIST,"name":"Fixture","complete":false,
                    "items":*items.lock().unwrap()}))
                .into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        browser_catalog_search::origin(&format!("http://{}", listener.local_addr().unwrap()))
            .unwrap();
    (
        origin,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}

async fn follow(db: &PgPool, user: Uuid, artist: &str, everything: bool) -> Result<()> {
    sqlx::query(
        "INSERT INTO music_followed_artists(user_id,artist_id,name,everything) VALUES($1,$2,'Fixture',$3)",
    )
    .bind(user)
    .bind(artist)
    .bind(everything)
    .execute(db)
    .await?;
    Ok(())
}

async fn due_again(db: &PgPool) -> Result<()> {
    sqlx::query("UPDATE followed_artist_checks SET checked_at=now()-interval '2 days'")
        .execute(db)
        .await?;
    Ok(())
}

async fn missing(db: &PgPool) -> Result<Vec<(Uuid, String)>> {
    Ok(missing_releases(db)
        .await?
        .into_iter()
        .map(|(user, album, _)| (user, album))
        .collect())
}

#[tokio::test]
async fn followers_get_what_comes_out_and_everything_only_when_asked() -> Result<()> {
    let (_scratch, _postgres, db) = isolated_database().await?;
    let (fan, collector, late, banned) = (uuid(1), uuid(2), uuid(3), uuid(4));
    for (user, status) in [
        (fan, "active"),
        (collector, "active"),
        (late, "active"),
        (banned, "pending"),
    ] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,'Fixture','unused',$3::text::user_status)")
            .bind(user).bind(format!("{user}@example.test")).bind(status).execute(&db).await?;
    }
    follow(&db, fan, "UCzzzzzzzzzzzzzzzzzzzzzz", false).await?;
    follow(&db, fan, ARTIST, false).await?;
    follow(&db, collector, ARTIST, true).await?;
    follow(&db, banned, ARTIST, true).await?;
    let this_year = Utc::now().year().to_string();
    let items = Arc::new(Mutex::new(vec![
        album("MPREb_now", "album", &this_year),
        album("MPREb_old", "album", "2001"),
    ]));
    let (origin, task) = catalog(items.clone()).await;

    // What was already out when the artist was followed is not new.
    check_artists(&db, &origin, &Default::default()).await?;
    ensure!(
        missing(&db).await?
            == [
                (collector, "MPREb_now".into()),
                (collector, "MPREb_old".into()),
                // Not on the artist page, so never taken for a new release.
                (collector, "MPREb_deep".into())
            ],
        "{:?}",
        missing(&db).await?
    );
    added(&db, collector, "MPREb_deep", None).await?;
    added(&db, collector, "MPREb_now", None).await?;
    added(&db, collector, "MPREb_old", Some(6)).await?;
    ensure!(missing(&db).await?.is_empty());

    // Not due yet, so a release that just came out waits for the next look.
    items
        .lock()
        .unwrap()
        .insert(0, album("MPREb_new", "single", &this_year));
    items
        .lock()
        .unwrap()
        .push(album("MPREb_reissue", "album", "1999"));
    check_artists(&db, &origin, &Default::default()).await?;
    ensure!(missing(&db).await?.is_empty());
    due_again(&db).await?;
    check_artists(&db, &origin, &Default::default()).await?;
    follow(&db, late, ARTIST, false).await?;
    // An old album that only now shows up is for the collector alone, after everyone's new release.
    ensure!(
        missing(&db).await?
            == [
                (fan, "MPREb_new".into()),
                (collector, "MPREb_new".into()),
                (collector, "MPREb_reissue".into())
            ],
        "{:?}",
        missing(&db).await?
    );

    // An unreadable artist keeps its place in line and loses nothing.
    let checks: i64 = sqlx::query_scalar("SELECT count(*) FROM followed_artist_checks")
        .fetch_one(&db)
        .await?;
    ensure!(checks == 2);

    // Plugins hear of what just came out, once.
    items.lock().unwrap().insert(0, album("MPREb_next", "ep", &this_year));
    items.lock().unwrap().push(album("MPREb_older", "album", "1998"));
    let page = query_artist(&origin, ARTIST).await.map_err(|_| anyhow::anyhow!("an artist page"))?;
    let (kept, noted) = happened::noted(record(&db, ARTIST, &page.items, true)).await;
    kept?;
    ensure!(noted == [happened::Happened::Released { artist: ARTIST.into(), album: "MPREb_next".into() }], "{noted:?}");
    ensure!(happened::noted(record(&db, ARTIST, &page.items, true)).await.1.is_empty());

    sqlx::query("DELETE FROM music_followed_artists WHERE artist_id=$1")
        .bind(ARTIST)
        .execute(&db)
        .await?;
    check_artists(&db, &origin, &Default::default()).await?;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM artist_releases")
        .fetch_one(&db)
        .await?;
    ensure!(left == 0);
    task.abort();
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn a_full_list_that_could_not_be_read_is_asked_for_again_soon() -> Result<()> {
    let (_scratch, _postgres, db) = isolated_database().await?;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'fan@example.test','Fixture','unused','active')")
        .bind(uuid(1)).execute(&db).await?;
    follow(&db, uuid(1), ARTIST, true).await?;
    let (origin, task) = catalog(Arc::default()).await;
    check_artists(&db, &origin, &Default::default()).await?;
    let soon: bool = sqlx::query_scalar(
        "SELECT checked_at<now()-make_interval(hours=>$1-2) FROM followed_artist_checks",
    )
    .bind(RECHECK_HOURS)
    .fetch_one(&db)
    .await?;
    ensure!(soon);
    task.abort();
    db.close().await;
    Ok(())
}

#[test]
fn last_years_releases_still_count_early_in_january() {
    let day = |text: &str| text.parse::<DateTime<Utc>>().unwrap();
    assert_eq!(recent_year(day("2026-01-10T00:00:00Z")), "2025");
    assert_eq!(recent_year(day("2026-12-10T00:00:00Z")), "2026");
}

#[tokio::test]
async fn following_is_saved_and_everything_needs_downloads() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (scratch, _postgres, db) = isolated_database().await?;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'fan@example.test','Fixture','unused','active')")
        .bind(uuid(1)).execute(&db).await?;
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','web')")
        .bind(hash("fan")).bind(uuid(1)).execute(&db).await?;
    let (_server, port) = serve(state(db.clone(), &scratch.0)).await?;
    let send = |method: &'static str, path: String, body: &'static str| async move {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        stream
            .write_all(
                format!(
                    "{method} {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://allowed.example\r\nCookie: mint_session=fan\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
        let mut response = String::new();
        stream.read_to_string(&mut response).await?;
        anyhow::Ok(response)
    };
    let path = format!("/api/music/artist-follows/{ARTIST}");
    let saved = send("PUT", path.clone(), r#"{"name":"Fixture"}"#).await?;
    ensure!(saved.contains(" 200 ") && saved.contains(r#"{"following":true}"#), "{saved}");
    // This server adds no songs, so the request is refused instead of never being met.
    let refused = send("PUT", path.clone(), r#"{"name":"Fixture","everything":true}"#).await?;
    ensure!(refused.contains(" 503 "), "{refused}");
    sqlx::query("UPDATE music_followed_artists SET everything=true")
        .execute(&db)
        .await?;
    // Following again, as an older app does, keeps the choice.
    send("PUT", path, r#"{"name":"Renamed"}"#).await?;
    let list = send("GET", "/api/music/artist-follows".into(), "").await?;
    ensure!(
        list.contains(r#""name":"Renamed""#) && list.contains(r#""everything":true"#),
        "{list}"
    );
    db.close().await;
    Ok(())
}
