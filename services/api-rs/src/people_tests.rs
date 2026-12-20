use super::*;

async fn members() -> (PgPool, [Uuid; 3], crate::analysis_read::tests::Scratch, crate::analysis_read::tests::Postgres) {
    let (scratch, postgres, pool) = crate::analysis_read::tests::isolated_database().await.unwrap();
    let ids = [1, 2, 3].map(|n| Uuid::from_u128(0x4000_8000_0000_0000_0000 + n));
    for (id, name) in ids.iter().zip(["Ada Host", "Bo Guest", "Cy Other"]) {
        sqlx::query("INSERT INTO users (id, email, name, password_hash, status) VALUES ($1, $1::text || '@fixture.example', $2, '', 'active')")
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
    }
    (pool, ids, scratch, postgres)
}

async fn run(db: &PgPool, sql: &str, binds: &[Uuid]) {
    binds.iter().fold(sqlx::query(sql), |query, id| query.bind(id)).execute(db).await.unwrap();
}

#[tokio::test]
async fn only_someone_inside_can_invite_and_the_invite_ends_with_the_jam() {
    let (db, [ada, bo, cy], _scratch, _postgres) = members().await;
    let jam = Uuid::from_u128(50);
    run(&db, "INSERT INTO jams (id, host_id, name, code, expires_at) VALUES ($1, $2, 'Party', 'ABCDEFGH', now() + interval '1 hour')", &[jam, ada]).await;
    run(&db, "INSERT INTO jam_members (jam_id, user_id, role) VALUES ($1, $2, 'host')", &[jam, ada]).await;
    let ask = |from, user_id| add_invite(&db, from, InviteBody { kind: Place::Jam, id: jam, user_id });
    assert!(!ask(cy, bo).await.unwrap() && !ask(ada, ada).await.unwrap() && !ask(ada, Uuid::from_u128(9)).await.unwrap());
    // Asking twice is one invite.
    assert!(ask(ada, bo).await.unwrap() && ask(ada, bo).await.unwrap());
    let seen = invites(&db, bo).await.unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!((&seen[0]["kind"], &seen[0]["title"], &seen[0]["code"], &seen[0]["from"]["name"]),
        (&json!("jam"), &json!("Party"), &json!("ABCDEFGH"), &json!("Ada Host")));
    assert!(invites(&db, cy).await.unwrap().is_empty());

    run(&db, "INSERT INTO jam_members (jam_id, user_id, role) VALUES ($1, $2, 'guest')", &[jam, bo]).await;
    assert!(invites(&db, bo).await.unwrap().is_empty());
    run(&db, "DELETE FROM jam_members WHERE user_id=$1", &[bo]).await;
    run(&db, "UPDATE jams SET ended_at=now() WHERE id=$1", &[jam]).await;
    assert!(invites(&db, bo).await.unwrap().is_empty());
    assert!(!ask(ada, cy).await.unwrap());
}

#[tokio::test]
async fn blend_and_playlist_invites_are_listed_together() {
    let (db, [ada, bo, _], _scratch, _postgres) = members().await;
    let (blend, playlist) = (Uuid::from_u128(60), Uuid::from_u128(61));
    run(&db, "INSERT INTO blends (id, creator_id, name, code) VALUES ($1, $2, 'Us', 'BCDEFGHJ')", &[blend, ada]).await;
    run(&db, "INSERT INTO blend_members (blend_id, user_id) VALUES ($1, $2)", &[blend, ada]).await;
    run(&db, "INSERT INTO music_collections (id, owner_id, title) VALUES ($1, $2, 'Road trip')", &[playlist, ada]).await;
    run(&db, "INSERT INTO music_members (collection_id, user_id) VALUES ($1, $2)", &[playlist, bo]).await;
    assert!(add_invite(&db, ada, InviteBody { kind: Place::Blend, id: blend, user_id: bo }).await.unwrap());
    let kinds: Vec<_> = invites(&db, bo).await.unwrap().iter().map(|i| i["kind"].as_str().unwrap().to_owned()).collect();
    assert_eq!(kinds, ["blend", "playlist"]);
    run(&db, "UPDATE users SET status='disabled' WHERE id=$1", &[ada]).await;
    assert!(invites(&db, bo).await.unwrap().is_empty());
}

#[tokio::test]
async fn only_what_someone_shares_can_be_seen_and_heard() {
    let (db, [ada, bo, _], _scratch, _postgres) = members().await;
    let (song, upload) = (Uuid::from_u128(0x4000_8000_0000_0000_0070), Uuid::from_u128(0x4000_8000_0000_0000_0071));
    run(&db, "INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Song', 'Band', 'ready', '/x', 'cobalt')", &[song]).await;
    run(&db, "INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Mine', 'Me', 'ready', '/y', 'upload')", &[upload]).await;
    run(&db, "INSERT INTO sessions (id, user_id, expires_at) VALUES ('s', $1, now() + interval '1 day')", &[ada]).await;
    let state = |track: Uuid, extra: Value| {
        let mut state = json!({"playing": true, "time": 5, "duration": 100, "trackId": track, "currentIndex": 0, "repeat": 0, "queue": [track, upload]});
        state.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        state
    };
    let device = Uuid::from_u128(80);
    let play = |state: Value| {
        let db = db.clone();
        async move {
            sqlx::query("INSERT INTO connected_devices (id, user_id, auth_session_id, token_hash, name, state) VALUES ($1, $2, 's', 'x', 'Phone', $3) \
                 ON CONFLICT (id) DO UPDATE SET state=excluded.state,last_seen_at=now()")
                .bind(device).bind(ada).bind(sqlx::types::Json(state)).execute(&db).await.unwrap();
        }
    };
    let seen = || async { (listening(&db, bo).await.unwrap().len(), !report(&db, bo, ada).await.unwrap()["playing"].is_null()) };
    play(state(song, json!({}))).await;
    assert_eq!(seen().await, (0, false), "off until Ada turns it on");
    run(&db, "UPDATE users SET share_listening=true WHERE id=$1", &[ada]).await;
    assert_eq!(seen().await, (1, true));
    assert!(listening(&db, ada).await.unwrap().is_empty());
    let heard = report(&db, bo, ada).await.unwrap();
    assert_eq!((&heard["playing"]["trackId"], &heard["playing"]["nextId"]), (&json!(song), &json!(upload)));

    let jam = Uuid::from_u128(90);
    run(&db, "INSERT INTO jams (id, host_id, name, code, expires_at) VALUES ($1, $2, 'Party', 'CDEFGHJK', now() + interval '1 hour')", &[jam, ada]).await;
    run(&db, "INSERT INTO jam_members (jam_id, user_id, role) VALUES ($1, $2, 'host')", &[jam, ada]).await;
    assert_eq!(listening(&db, bo).await.unwrap()[0]["jamCode"], "CDEFGHJK");
    run(&db, "INSERT INTO jam_members (jam_id, user_id, role, left_at) VALUES ($1, $2, 'guest', now())", &[jam, bo]).await;
    assert!(listening(&db, bo).await.unwrap()[0]["jamCode"].is_null(), "a removed guest doesn't see the new code");

    play(state(song, json!({"playing": false}))).await;
    assert_eq!(seen().await, (0, true), "someone playing along hears the pause");
    play(state(song, json!({"with": bo}))).await;
    assert_eq!(seen().await, (0, true));
    play(state(song, json!({"along": true}))).await;
    assert_eq!(seen().await, (0, false));
    play(state(upload, json!({}))).await;
    assert_eq!(seen().await, (0, false), "uploads are private");
    play(state(song, json!({}))).await;
    run(&db, "UPDATE tracks SET explicit=true WHERE id=$1", &[song]).await;
    run(&db, "UPDATE users SET clean_only=true WHERE id=$1", &[bo]).await;
    assert_eq!(seen().await, (0, false));
    run(&db, "UPDATE users SET clean_only=false WHERE id=$1", &[bo]).await;
    run(&db, "INSERT INTO music_preferences (user_id, private_session) VALUES ($1, true)", &[ada]).await;
    assert_eq!(seen().await, (0, false), "a private session stays private");
    run(&db, "UPDATE music_preferences SET private_session=false WHERE user_id=$1", &[ada]).await;
    run(&db, "UPDATE connected_devices SET last_seen_at=now()-interval '1 minute' WHERE id=$1", &[device]).await;
    assert_eq!(seen().await, (0, false));
}

#[test]
fn photos_become_small_squares_and_other_files_are_refused() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(900, 400).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let small = small_square(png.get_ref()).unwrap();
    let read = image::load_from_memory_with_format(&small, image::ImageFormat::Jpeg).unwrap();
    assert_eq!((read.width(), read.height()), (PHOTO_SIZE, PHOTO_SIZE));
    assert!(small_square(b"<svg onload=alert(1)>").is_none() && small_square(&png.get_ref()[..60]).is_none());
}

#[test]
fn names_are_trimmed_and_bounded() {
    assert_eq!(profile_name("  Ada  "), Some("Ada".into()));
    assert!(["", "   ", "a\nb"].iter().all(|name| profile_name(name).is_none()) && profile_name(&"x".repeat(81)).is_none());
}
