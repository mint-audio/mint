use super::*;
use crate::collection_store::{collection_detail_page, mutate_browser_collection_in};

async fn members() -> (PgPool, [Uuid; 3], crate::analysis_read::tests::Scratch, crate::analysis_read::tests::Postgres) {
    let (scratch, postgres, pool) = crate::analysis_read::tests::isolated_database().await.unwrap();
    let ids = [1, 2, 3].map(|n| Uuid::from_u128(0x4000_8000_0000_0000_0000 + n));
    for (id, name) in ids.iter().zip(["Ada Host", "Bo Guest", "Cy Other"]) {
        sqlx::query("INSERT INTO users (id, email, name, password_hash, status) VALUES ($1, $1::text || '@fixture.example', $2, '', 'active')")
            .bind(id).bind(name).execute(&pool).await.unwrap();
    }
    (pool, ids, scratch, postgres)
}

async fn run(db: &PgPool, sql: &str, binds: &[Uuid]) {
    binds.iter().fold(sqlx::query(sql), |query, id| query.bind(id)).execute(db).await.unwrap();
}

async fn change(db: &PgPool, user: Uuid, id: Uuid, input: Value) -> Result<Value, u16> {
    let mut tx = db.begin().await.unwrap();
    let done = mutate_browser_collection_in(&mut tx, user, id, input).await.map_err(|error| error.status);
    if done.is_ok() { tx.commit().await.unwrap(); }
    done
}

#[tokio::test]
async fn following_is_counted_and_listed_both_ways() {
    let (db, [ada, bo, cy], _scratch, _postgres) = members().await;
    assert!(set_follow(&db, bo, ada, true).await.unwrap().is_some() && set_follow(&db, bo, ada, true).await.unwrap().is_some());
    assert!(set_follow(&db, ada, ada, true).await.unwrap().is_none() && set_follow(&db, ada, Uuid::from_u128(9), true).await.unwrap().is_none());
    let seen = read(&db, bo, ada).await.unwrap().unwrap();
    assert_eq!((&seen["followers"], &seen["following"], &seen["follows"], &seen["me"]), (&json!(1), &json!(true), &json!(0), &json!(false)));
    let own = read(&db, bo, bo).await.unwrap().unwrap();
    assert_eq!((&own["follows"], &own["me"]), (&json!(1), &json!(true)));
    let fans = list(&db, cy, ada, "u.id=x.user_id AND x.followed_id=$2").await.unwrap().unwrap();
    assert_eq!((&fans["people"][0]["name"], &fans["people"][0]["following"]), (&json!("Bo Guest"), &json!(false)));
    // Someone who is gone isn't counted.
    run(&db, "UPDATE users SET status='disabled' WHERE id=$1", &[bo]).await;
    assert_eq!(read(&db, cy, ada).await.unwrap().unwrap()["followers"], json!(0));
    assert!(read(&db, cy, bo).await.unwrap().is_none());
    run(&db, "UPDATE users SET status='active' WHERE id=$1", &[bo]).await;
    set_follow(&db, bo, ada, false).await.unwrap();
    assert_eq!(read(&db, bo, ada).await.unwrap().unwrap()["following"], json!(false));
}

#[tokio::test]
async fn people_are_found_by_the_start_of_a_name_and_never_by_email() {
    let (db, [ada, bo, _], _scratch, _postgres) = members().await;
    let names = |query: &'static str| { let db = db.clone(); async move {
        named(&db, ada, query).await.unwrap().iter().map(|one| one["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    } };
    assert_eq!(names("gue").await, ["Bo Guest"]);
    assert_eq!(names("Ada").await, ["Ada Host"]);
    assert!(names("uest").await.is_empty() && names("%").await.is_empty() && names("fixture").await.is_empty());
    run(&db, "UPDATE users SET name='Al' WHERE id<>$1 AND id<>$2", &[ada, bo]).await;
    set_follow(&db, ada, bo, true).await.unwrap();
    run(&db, "UPDATE users SET name='Alto' WHERE id=$1", &[bo]).await;
    assert_eq!(names("al").await, ["Alto", "Al"], "people you follow come first");
}

#[tokio::test]
async fn a_playlist_is_public_until_its_owner_makes_it_private() {
    let (db, [ada, bo, cy], _scratch, _postgres) = members().await;
    let (song, upload, list) = (Uuid::from_u128(70), Uuid::from_u128(71), Uuid::from_u128(72));
    run(&db, "INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Song', 'Band', 'ready', '/x', 'cobalt')", &[song]).await;
    run(&db, "INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Mine', 'Me', 'ready', '/y', 'upload')", &[upload]).await;
    run(&db, "INSERT INTO music_collections (id, owner_id, title) VALUES ($1, $2, 'Road trip')", &[list, ada]).await;
    run(&db, "INSERT INTO music_entries (collection_id, track_id, position) VALUES ($1, $2, 0), ($1, $3, 1)", &[list, song, upload]).await;
    let shown = |user| { let db = db.clone(); async move { read(&db, user, ada).await.unwrap().unwrap()["playlists"].clone() } };
    let open = |user| { let db = db.clone(); async move { collection_detail_page(&db, user, list, Some(0), None).await.map_err(|error| error.status) } };
    let found = |user, query: &'static str| { let db = db.clone(); async move { super::shown(&mut db.begin().await.unwrap(), user, Shown::Named(query)).await.unwrap() } };
    assert_eq!(found(bo, "tri").await[0]["ownerName"], json!("Ada Host"), "a new playlist can be found");
    assert!(found(ada, "tri").await.is_empty() && found(bo, "rip").await.is_empty(), "your own are in your library already");
    assert_eq!(everyone(&db, ada).await.unwrap().iter().map(|one| one["playlists"].as_i64().unwrap()).collect::<Vec<_>>(), [1, 0, 0]);
    change(&db, ada, list, json!({"action": "profile", "shown": false})).await.unwrap();
    assert!(found(bo, "tri").await.is_empty());
    assert_eq!(shown(bo).await, json!([]));
    assert_eq!(open(bo).await.unwrap_err(), 404);
    assert_eq!(change(&db, bo, list, json!({"action": "save"})).await, Err(404));

    change(&db, ada, list, json!({"action": "profile", "shown": true})).await.unwrap();
    let seen = shown(bo).await;
    assert_eq!((&seen[0]["title"], &seen[0]["songs"], &seen[0]["saved"]), (&json!("Road trip"), &json!(1), &json!(false)), "a private upload stays private");
    let page = open(bo).await.unwrap();
    assert_eq!((&page["role"], &page["saved"], &page["onProfile"], page["entries"].as_array().unwrap().len()), (&json!("viewer"), &json!(false), &json!(true), 1));
    assert_eq!(change(&db, bo, list, json!({"action": "append", "revision": 1, "trackIds": [song]})).await, Err(403));
    assert_eq!(change(&db, bo, list, json!({"action": "profile", "shown": false})).await, Err(403));

    // Whoever saved it keeps it when it leaves the page; nobody else does.
    change(&db, bo, list, json!({"action": "save"})).await.unwrap();
    assert_eq!(open(bo).await.unwrap()["saved"], json!(true));
    change(&db, ada, list, json!({"action": "profile", "shown": false})).await.unwrap();
    assert_eq!(shown(cy).await, json!([]));
    assert!(open(bo).await.is_ok() && open(cy).await.is_err());

    run(&db, "UPDATE music_collections SET rules='{\"order\":\"artist\",\"limit\":10}' WHERE id=$1", &[list]).await;
    assert_eq!(change(&db, ada, list, json!({"action": "profile", "shown": true})).await, Err(400));
    run(&db, "UPDATE music_collections SET on_profile=true WHERE id=$1", &[list]).await;
    assert_eq!(open(cy).await.unwrap_err(), 404, "a smart playlist stays with its owner");
    let own = open(ada).await.unwrap();
    assert_eq!((&own["pinned"], &own["folderId"]), (&json!(false), &Value::Null));
}

#[tokio::test]
async fn top_artists_show_unless_turned_off() {
    let (db, [ada, bo, _], _scratch, _postgres) = members().await;
    for (n, artist, plays) in [(70u128, "Band", 1), (71, "Choir", 2)] {
        let id = Uuid::from_u128(n);
        sqlx::query("INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Song', $2, 'ready', $1::text, 'cobalt')").bind(id).bind(artist).execute(&db).await.unwrap();
        for _ in 0..plays { run(&db, "INSERT INTO music_history (user_id, track_id, listened_ms) VALUES ($1, $2, 60000)", &[ada, id]).await; }
    }
    let seen = || async { read(&db, bo, ada).await.unwrap().unwrap()["artists"].as_array().unwrap().iter().map(|one| one["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>() };
    assert_eq!(seen().await, ["Choir", "Band"]);
    run(&db, "UPDATE users SET share_artists=false WHERE id=$1", &[ada]).await;
    assert!(seen().await.is_empty());
}
