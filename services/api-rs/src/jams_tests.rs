use super::*;

const OPEN: Settings = Settings { guests_can_add: true, guests_can_control: false };
const CLOSED: Settings = Settings { guests_can_add: false, guests_can_control: false };

fn playing(entry: i64, position_ms: i64, at: i64) -> Playback {
    Playback { entry: Some(entry), playing: true, position_ms, updated_at_ms: at }
}

#[test]
fn permissions_follow_host_settings() {
    let (me, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
    assert!(may_add(false, OPEN) && !may_add(false, CLOSED) && may_add(true, CLOSED));
    assert!(!may_control(false, OPEN) && may_control(true, OPEN));
    assert!(may_control(false, Settings { guests_can_control: true, ..CLOSED }));
    assert!(may_edit_entry(false, OPEN, me, me));
    assert!(!may_edit_entry(false, OPEN, other, me));
    assert!(!may_edit_entry(false, CLOSED, me, me));
    assert!(may_edit_entry(true, CLOSED, other, me));
    assert!(Action::Pause.needs_control() && !Action::Ended(1).needs_control());
}

#[test]
fn position_advances_only_while_playing() {
    assert_eq!(playing(1, 1000, 10_000).position_at(14_000), 5000);
    assert_eq!(playing(1, 1000, 10_000).position_at(9_000), 1000);
    let paused = Playback { playing: false, ..playing(1, 1000, 10_000) };
    assert_eq!(paused.position_at(99_000), 1000);
    let out = apply(&playing(1, 1000, 10_000), &[1], Action::Pause, 12_000).unwrap().unwrap();
    assert_eq!((out.playing, out.position_ms), (false, 3000));
}

#[test]
fn ended_advances_once_and_ignores_stale_reports() {
    let order = [1, 2, 3];
    let start = playing(1, 0, 0);
    let next = apply(&start, &order, Action::Ended(1), 5000).unwrap().unwrap();
    assert_eq!((next.entry, next.playing, next.position_ms), (Some(2), true, 0));
    // A second client reporting the same entry after the advance changes nothing.
    assert_eq!(apply(&next, &order, Action::Ended(1), 5100), Ok(None));
    let paused = Playback { playing: false, ..start };
    assert_eq!(apply(&paused, &order, Action::Ended(1), 5000), Ok(None));
}

#[test]
fn ended_on_last_entry_stops() {
    let end = apply(&playing(3, 0, 0), &[1, 2, 3], Action::Ended(3), 9000).unwrap().unwrap();
    assert_eq!((end.entry, end.playing, end.position_ms), (Some(3), false, 0));
}

#[test]
fn transport_actions() {
    let order = [1, 2, 3];
    let p = playing(2, 0, 0);
    assert_eq!(apply(&p, &order, Action::Next, 100).unwrap().unwrap().entry, Some(3));
    assert_eq!(apply(&p, &order, Action::Previous, 1000).unwrap().unwrap().entry, Some(1));
    let restart = apply(&p, &order, Action::Previous, 4000).unwrap().unwrap();
    assert_eq!((restart.entry, restart.position_ms), (Some(2), 0));
    assert_eq!(apply(&p, &order, Action::Jump(3), 0).unwrap().unwrap().entry, Some(3));
    assert!(apply(&p, &order, Action::Jump(9), 0).is_err());
    assert!(apply(&Playback { entry: None, ..p.clone() }, &[], Action::Play(None), 0).is_err());
    let seek = apply(&p, &order, Action::Seek(42_000), 7).unwrap().unwrap();
    assert_eq!((seek.position_ms, seek.updated_at_ms, seek.playing), (42_000, 7, true));
    let play = apply(&Playback { entry: None, playing: false, position_ms: 0, updated_at_ms: 0 }, &order, Action::Play(None), 5)
        .unwrap()
        .unwrap();
    assert_eq!((play.entry, play.playing), (Some(1), true));
}

#[test]
fn queue_edits() {
    assert_eq!(insert_entries(&[1, 2, 3], Some(2), &[8, 9], true), vec![1, 2, 8, 9, 3]);
    assert_eq!(insert_entries(&[1, 2, 3], Some(2), &[8], false), vec![1, 2, 3, 8]);
    assert_eq!(insert_entries(&[], None, &[8], true), vec![8]);
    assert_eq!(move_entry(&[1, 2, 3], 1, 2), Some(vec![2, 3, 1]));
    assert_eq!(move_entry(&[1, 2, 3], 3, 0), Some(vec![3, 1, 2]));
    assert_eq!(move_entry(&[1, 2, 3], 1, 99), Some(vec![2, 3, 1]));
    assert_eq!(move_entry(&[1, 2], 7, 0), None);
    assert_eq!(remove_entry(&[1, 2, 3], Some(2), 2), Some((vec![1, 3], Some(3))));
    assert_eq!(remove_entry(&[1, 2, 3], Some(3), 3), Some((vec![1, 2], Some(2))));
    assert_eq!(remove_entry(&[1], Some(1), 1), Some((vec![], None)));
    assert_eq!(remove_entry(&[1, 2, 3], Some(1), 3), Some((vec![1, 2], Some(1))));
    assert_eq!(remove_entry(&[1], Some(1), 5), None);
}

#[test]
fn codes_and_names() {
    let code = new_code();
    assert_eq!(code.len(), CODE_LEN);
    assert_eq!(normalize_code(&code.to_lowercase()), Some(code.clone()));
    assert_eq!(normalize_code(&format!("{}-{}", &code[..4], &code[4..])), Some(code));
    assert_eq!(normalize_code("ABC"), None);
    assert_eq!(normalize_code("ABCDEFG0"), None);
    assert_eq!(default_name("Ada Lovelace"), "Ada's Jam");
    assert_eq!(clean_name("  Road trip "), Some("Road trip".into()));
    assert_eq!(clean_name("   "), None);
    assert_eq!(clean_name(&"x".repeat(61)), None);
}

#[test]
fn song_lists_are_bounded_and_validated() {
    let ids = |n: usize| (0..n).map(|_| Uuid::new_v4().to_string()).collect::<Vec<_>>();
    assert!(matches!(
        parse_queue(QueueBody::Replace { track_ids: ids(3), start_index: Some(1) }),
        Ok(QueueOp::Replace { start: 1, .. })
    ));
    assert!(parse_queue(QueueBody::Replace { track_ids: vec![], start_index: None }).is_err());
    assert!(parse_queue(QueueBody::Replace { track_ids: ids(MAX_SONGS + 1), start_index: None }).is_err());
    assert!(parse_queue(QueueBody::Add { track_ids: ids(MAX_SONGS), play_next: None }).is_ok());
    assert!(parse_queue(QueueBody::Add { track_ids: ids(MAX_SONGS + 1), play_next: None }).is_err());
    assert!(parse_queue(QueueBody::Replace { track_ids: vec!["nope".into()], start_index: None }).is_err());
}

type Fixture = (State, Uuid, Uuid, crate::analysis_read::tests::Scratch, crate::analysis_read::tests::Postgres);

/// A host and a guest on an isolated PostgreSQL server.
async fn fixture() -> Fixture {
    let (scratch, postgres, pool) = crate::analysis_read::tests::isolated_database().await.unwrap();
    let (host, guest) = (Uuid::from_u128(1), Uuid::from_u128(2));
    for (id, name) in [(host, "Ada Host"), (guest, "Bo Guest")] {
        sqlx::query("INSERT INTO users (id, email, name, password_hash) VALUES ($1, $1::text || '@fixture.example', $2, '')")
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
    }
    let state = crate::analysis_read::tests::state(pool, std::path::Path::new("/nonexistent"));
    (state, host, guest, scratch, postgres)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap()
}

#[tokio::test]
async fn an_album_joins_the_queue_without_its_missing_songs() {
    let (state, host, _, _scratch, _postgres) = fixture().await;
    let songs = [10, 11, 12].map(Uuid::from_u128);
    for (id, stage) in songs.iter().zip(["ready", "queued", "ready"]) {
        sqlx::query("INSERT INTO tracks (id, title, artist, stage, file_path) VALUES ($1, 'Song', 'Band', $2::stage, '/x')")
            .bind(id)
            .bind(stage)
            .execute(&state.db)
            .await
            .unwrap();
    }
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let id = Uuid::parse_str(text(&jam, "id")).unwrap();
    let add = |track_ids: Vec<Uuid>| queue_jam(&state, host, id, QueueOp::Add { track_ids, play_next: false });
    let view = add(vec![songs[2], songs[1], songs[0]]).await.ok().unwrap();
    let queued: Vec<_> = view["queue"].as_array().unwrap().iter().map(|e| text(e, "trackId").to_owned()).collect();
    assert_eq!(queued, [songs[2].to_string(), songs[0].to_string()]);
    assert!(matches!(add(vec![songs[1]]).await, Err(JamErr::Unprocessable(_))));
}

#[tokio::test]
async fn an_invite_shows_who_is_there_until_the_jam_ends() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let jam = create_jam(&state, host, Some("Road trip".into())).await.ok().unwrap();
    let (id, code) = (Uuid::parse_str(text(&jam, "id")).unwrap(), text(&jam, "code").to_lowercase());
    join_jam(&state, guest, &code).await.ok().unwrap();
    let seen = preview_jam(&state, &code).await.ok().unwrap();
    assert_eq!((text(&seen, "name"), text(&seen, "hostId")), ("Road trip", host.to_string().as_str()));
    let names: Vec<_> = seen["members"].as_array().unwrap().iter().map(|m| text(m, "name")).collect();
    assert_eq!(names, ["Ada Host", "Bo Guest"]);
    assert!(matches!(preview_jam(&state, "ABCDEFGH").await, Err(JamErr::NotFound)));
    leave_jam(&state, guest, id, false).await.ok().unwrap();
    assert_eq!(preview_jam(&state, &code).await.ok().unwrap()["members"].as_array().unwrap().len(), 1);
    leave_jam(&state, host, id, true).await.ok().unwrap();
    assert!(matches!(preview_jam(&state, &code).await, Err(JamErr::NotFound)));
}

#[tokio::test]
async fn joining_again_forgets_where_the_member_listened() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let (id, code) = (Uuid::parse_str(text(&jam, "id")).unwrap(), text(&jam, "code"));
    let device = |view: &Value| view["members"][1]["audioDevice"]["id"].as_str().map(str::to_owned);
    join_jam(&state, guest, code).await.ok().unwrap();
    let on = claim_audio(&state, guest, id, Some("tab".into()), "Chrome".into()).await.ok().unwrap();
    assert_eq!(device(&on).as_deref(), Some("tab"));
    // Opening the invite once more changes nothing; leaving and coming back does.
    assert_eq!(device(&join_jam(&state, guest, code).await.ok().unwrap()).as_deref(), Some("tab"));
    leave_jam(&state, guest, id, false).await.ok().unwrap();
    assert_eq!(device(&join_jam(&state, guest, code).await.ok().unwrap()), None);
}

#[tokio::test]
async fn private_uploads_stay_out_of_a_jam() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let (upload, song) = (Uuid::from_u128(10), Uuid::from_u128(11));
    for (id, source) in [(upload, "upload"), (song, "cobalt")] {
        sqlx::query("INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Song', 'Band', 'ready', '/x', $2::source)")
            .bind(id)
            .bind(source)
            .execute(&state.db)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO user_tracks (user_id, track_id, origin) VALUES ($1, $2, 'upload')")
        .bind(host)
        .bind(upload)
        .execute(&state.db)
        .await
        .unwrap();
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let id = Uuid::parse_str(text(&jam, "id")).unwrap();
    join_jam(&state, guest, text(&jam, "code")).await.ok().unwrap();
    let refused = |result: Res<Value>| match result {
        Err(JamErr::Unprocessable(message)) => message,
        _ => panic!("the upload was not refused"),
    };
    let add = || QueueOp::Add { track_ids: vec![upload], play_next: false };
    assert!(refused(queue_jam(&state, host, id, add()).await).contains("private"));
    // Someone else doesn't learn that the song exists.
    assert!(refused(queue_jam(&state, guest, id, add()).await).contains("not available"));
    let view = queue_jam(&state, host, id, QueueOp::Replace { track_ids: vec![upload, song], start: 0 }).await.ok().unwrap();
    let queued: Vec<_> = view["queue"].as_array().unwrap().iter().map(|e| text(e, "trackId").to_owned()).collect();
    assert_eq!(queued, [song.to_string()]);
}

#[tokio::test]
async fn a_removed_guest_cannot_come_back_with_the_old_code() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let (id, code) = (Uuid::parse_str(text(&jam, "id")).unwrap(), text(&jam, "code"));
    join_jam(&state, guest, code).await.ok().unwrap();
    // An older invite would show the new code.
    sqlx::query("INSERT INTO member_invites(user_id,from_id,jam_id) VALUES($1,$2,$3)").bind(guest).bind(host).bind(id).execute(&state.db).await.unwrap();
    let view = host_jam(&state, host, id, HostChange::Remove(guest)).await.ok().unwrap();
    let invites: i64 = sqlx::query_scalar("SELECT count(*) FROM member_invites").fetch_one(&state.db).await.unwrap();
    assert_eq!(invites, 0);
    assert_ne!(text(&view, "code"), code);
    assert_eq!(view["members"].as_array().unwrap().len(), 1);
    assert!(matches!(join_jam(&state, guest, code).await, Err(JamErr::NotFound)));
    assert!(matches!(read_jam(&state, guest, id, None, false, None).await, Err(JamErr::Gone)));
    // A new invite from the host still works.
    assert!(join_jam(&state, guest, text(&view, "code")).await.is_ok());
}

#[tokio::test]
async fn the_jam_goes_on_when_its_host_leaves() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let third = Uuid::from_u128(3);
    sqlx::query("INSERT INTO users (id, email, name, password_hash) VALUES ($1, 'cy@fixture.example', 'Cy', '')")
        .bind(third)
        .execute(&state.db)
        .await
        .unwrap();
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let (id, code) = (Uuid::parse_str(text(&jam, "id")).unwrap(), text(&jam, "code"));
    assert!(jam["nextHostId"].is_null());
    // The one who has been there longest is next, whatever their id.
    join_jam(&state, third, code).await.ok().unwrap();
    let view = join_jam(&state, guest, code).await.ok().unwrap();
    assert_eq!(text(&view, "nextHostId"), third.to_string());

    leave_jam(&state, host, id, false).await.ok().unwrap();
    assert!(matches!(read_jam(&state, host, id, None, false, None).await, Err(JamErr::Gone)));
    let view = read_jam(&state, third, id, None, false, None).await.ok().unwrap();
    assert_eq!((text(&view, "hostId"), text(&view, "role")), (third.to_string().as_str(), "host"));
    assert!(host_jam(&state, third, id, HostChange::RotateCode).await.is_ok());

    // The first host comes back as a guest, and starting another Jam hands this one over too.
    let view = join_jam(&state, host, text(&read_jam(&state, third, id, None, false, None).await.ok().unwrap(), "code")).await.ok().unwrap();
    assert_eq!(view["isHost"], false);
    assert!(matches!(leave_jam(&state, host, id, true).await, Err(JamErr::Forbidden)));
    create_jam(&state, third, None).await.ok().unwrap();
    let view = read_jam(&state, guest, id, None, false, None).await.ok().unwrap();
    assert_eq!((text(&view, "hostId"), view["members"].as_array().unwrap().len()), (guest.to_string().as_str(), 2));

    leave_jam(&state, host, id, false).await.ok().unwrap();
    leave_jam(&state, guest, id, false).await.ok().unwrap();
    let ended: bool = sqlx::query_scalar("SELECT ended_at IS NOT NULL FROM jams WHERE id=$1").bind(id).fetch_one(&state.db).await.unwrap();
    assert!(ended);
}

#[tokio::test]
async fn a_host_can_still_end_the_jam_for_everyone() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let id = Uuid::parse_str(text(&jam, "id")).unwrap();
    join_jam(&state, guest, text(&jam, "code")).await.ok().unwrap();
    leave_jam(&state, host, id, true).await.ok().unwrap();
    assert!(matches!(read_jam(&state, guest, id, None, false, None).await, Err(JamErr::Gone)));
}

#[tokio::test]
async fn a_visitor_with_the_code_adds_songs_until_the_host_says_no() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let songs = [10, 11, 12].map(Uuid::from_u128);
    for (id, source) in songs.iter().zip(["cobalt", "cobalt", "upload"]) {
        sqlx::query("INSERT INTO tracks (id, title, artist, stage, file_path, source) VALUES ($1, 'Song', 'Band', 'ready', '/x', $2::source)")
            .bind(id)
            .bind(source)
            .execute(&state.db)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO user_tracks (user_id, track_id, origin) VALUES ($1, $2, 'upload')")
        .bind(host)
        .bind(songs[2])
        .execute(&state.db)
        .await
        .unwrap();
    let jam = create_jam(&state, host, Some("Party".into())).await.ok().unwrap();
    let (id, code) = (Uuid::parse_str(text(&jam, "id")).unwrap(), text(&jam, "code"));
    let view = join_jam(&state, guest, code).await.ok().unwrap();
    assert_eq!(view["settings"]["visitorsCanAdd"], true);
    queue_jam(&state, host, id, QueueOp::Add { track_ids: vec![songs[0]], play_next: false }).await.ok().unwrap();
    visitor_add(&state, code, "Sam", songs[1]).await.ok().unwrap();
    // Neither the song nor that it exists is a visitor's business.
    assert!(matches!(visitor_add(&state, code, "Sam", songs[2]).await, Err(JamErr::Unprocessable(m)) if m.contains("not available")));

    let seen = visit_jam(&state, &code.to_lowercase()).await.ok().unwrap();
    assert_eq!((text(&seen, "name"), text(&seen, "hostName")), ("Party", "Ada"));
    let by: Vec<_> = seen["queue"].as_array().unwrap().iter().map(|e| (text(e, "addedBy"), e["current"] == true)).collect();
    assert_eq!(by, [("Ada", true), ("Sam", false)]);
    let view = read_jam(&state, guest, id, None, false, None).await.ok().unwrap();
    assert_eq!(text(&view["queue"][1]["addedBy"], "name"), "Sam");
    let entry = view["queue"][1]["entryId"].as_i64().unwrap();
    assert!(matches!(queue_jam(&state, guest, id, QueueOp::Remove(entry)).await, Err(JamErr::Forbidden)));
    let set = |user, guests_can_add, visitors_can_add| {
        host_jam(&state, user, id, HostChange::Settings(SettingsPatch { name: None, guests_can_add, guests_can_control: None, visitors_can_add }))
    };
    for (guests, visitors) in [(None, Some(false)), (Some(false), Some(true))] {
        set(host, guests, visitors).await.ok().unwrap();
        assert_eq!(visit_jam(&state, code).await.ok().unwrap(), json!({"open": false}));
        assert!(matches!(visitor_add(&state, code, "Sam", songs[1]).await, Err(JamErr::Forbidden)));
    }
    set(host, Some(true), None).await.ok().unwrap();
    // The host who let Sam in is an ordinary guest after coming back.
    leave_jam(&state, host, id, false).await.ok().unwrap();
    join_jam(&state, host, code).await.ok().unwrap();
    assert!(matches!(queue_jam(&state, host, id, QueueOp::Remove(entry)).await, Err(JamErr::Forbidden)));
    queue_jam(&state, guest, id, QueueOp::Remove(entry)).await.ok().unwrap();
    leave_jam(&state, guest, id, true).await.ok().unwrap();
    assert!(matches!(visit_jam(&state, code).await, Err(JamErr::NotFound)));
    assert!(matches!(visitor_add(&state, code, "Sam", songs[1]).await, Err(JamErr::NotFound)));
}

#[test]
fn reactions_pass_once_and_fade() {
    let jam = Uuid::new_v4();
    push_reaction(jam, REACTIONS[0], "a".into(), 50_000);
    push_reaction(jam, REACTIONS[1], "b".into(), 50_000);
    let ids = |seen, now| reactions_after(jam, seen, now).iter().map(|r| r["id"].as_i64().unwrap()).collect::<Vec<_>>();
    // Two in the same moment are still told apart.
    assert_eq!(ids(0, 50_100), [50_000, 50_001]);
    assert_eq!(ids(50_000, 50_100), [50_001]);
    assert!(ids(50_001, 50_100).is_empty() && ids(0, 50_001 + REACTION_MS).is_empty());
    for _ in 0..MAX_REACTIONS * 2 {
        push_reaction(jam, REACTIONS[0], "a".into(), 50_200);
    }
    assert_eq!(ids(0, 50_300).len(), MAX_REACTIONS);
}

#[tokio::test]
async fn a_reaction_wakes_a_waiting_member_without_changing_the_jam() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let id = Uuid::parse_str(text(&jam, "id")).unwrap();
    let view = join_jam(&state, guest, text(&jam, "code")).await.ok().unwrap();
    let (revision, seen) = (view["revision"].as_i64(), view["serverNowMs"].as_i64());
    let waiting = read_jam(&state, host, id, revision, true, seen);
    let send = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        react_jam(&state, guest, id, REACTIONS[1], "tab".into()).await
    };
    let (got, sent) = timeout(Duration::from_secs(3), async { tokio::join!(waiting, send) }).await.unwrap();
    assert!(sent.is_ok());
    let got = got.ok().unwrap();
    assert_eq!((got["unchanged"] == true, text(&got["reacted"][0], "emoji"), text(&got["reacted"][0], "from")), (true, REACTIONS[1], "tab"));
    // It is not shown twice, and only members react.
    let again = read_jam(&state, host, id, revision, false, got["reacted"][0]["id"].as_i64()).await.ok().unwrap();
    assert!(again["reacted"].is_null());
    assert!(matches!(react_jam(&state, Uuid::from_u128(9), id, REACTIONS[0], "x".into()).await, Err(JamErr::NotFound)));
}

#[tokio::test]
async fn others_still_hear_at_once_after_somebody_leaves() {
    let (state, host, guest, _scratch, _postgres) = fixture().await;
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let id = Uuid::parse_str(text(&jam, "id")).unwrap();
    join_jam(&state, guest, text(&jam, "code")).await.ok().unwrap();
    leave_jam(&state, guest, id, false).await.ok().unwrap();
    let revision = read_jam(&state, host, id, None, false, None).await.ok().unwrap()["revision"].as_i64();
    let waiting = read_jam(&state, host, id, revision, true, None);
    let other = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        // The one who left asks once more, and only then something changes.
        assert!(matches!(read_jam(&state, guest, id, None, true, None).await, Err(JamErr::Gone)));
        host_jam(&state, host, id, HostChange::RotateCode).await
    };
    let (got, changed) = timeout(Duration::from_secs(3), async { tokio::join!(waiting, other) }).await.unwrap();
    assert_eq!(got.ok().unwrap()["code"], changed.ok().unwrap()["code"]);
}

#[tokio::test]
async fn removing_the_last_song_stops_the_music() {
    let (state, host, _, _scratch, _postgres) = fixture().await;
    let songs = [10, 11].map(Uuid::from_u128);
    for id in songs {
        sqlx::query("INSERT INTO tracks (id, title, artist, stage, file_path) VALUES ($1, 'Song', 'Band', 'ready', '/x')")
            .bind(id)
            .execute(&state.db)
            .await
            .unwrap();
    }
    let jam = create_jam(&state, host, None).await.ok().unwrap();
    let id = Uuid::parse_str(text(&jam, "id")).unwrap();
    let view = queue_jam(&state, host, id, QueueOp::Replace { track_ids: songs.to_vec(), start: 1 }).await.ok().unwrap();
    let view = queue_jam(&state, host, id, QueueOp::Remove(view["playback"]["entryId"].as_i64().unwrap())).await.ok().unwrap();
    assert_eq!((view["queue"].as_array().unwrap().len(), &view["playback"]["playing"]), (1, &json!(false)));
}
