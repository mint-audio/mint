use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use tower::ServiceExt;

const TOKEN: &str = "fixture-demand-token-not-a-real-secret-12345";
const ALBUM: &str = "musicbrainz:global:album:22222222-2222-4222-8222-222222222222";

async fn post(router: Router, body: &str, auth: bool) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/albums/hydrate")
        .header("content-type", "application/json");
    if auth {
        request = request.header("authorization", format!("Bearer {TOKEN}"));
    }
    let response = router
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
async fn hydration_authentication_validation_and_unsupported_sources_fail_closed() {
    let disabled = app(AppState::new(None).unwrap());
    assert_eq!(post(disabled, "{}", true).await.0, StatusCode::NOT_FOUND);
    assert!(app_with_tokens(AppState::new(None).unwrap(), None, Some("bad".into())).is_err());
    let router = app_with_tokens(AppState::new(None).unwrap(), None, Some(TOKEN.into())).unwrap();
    assert_eq!(
        post(router.clone(), "{}", false).await.0,
        StatusCode::UNAUTHORIZED
    );
    for body in [
        r#"{"keys":[]}"#,
        r#"{"keys":["a","b","c","d","e"]}"#,
        r#"{"keys":["a/b"]}"#,
        r#"{"keys":["a"],"wait_ms":5001}"#,
        r#"{"keys":["a"],"wait_ms":-1}"#,
    ] {
        assert_eq!(
            post(router.clone(), body, true).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        post(
            router.clone(),
            r#"{"keys":["spotify:global:album:fixture"]}"#,
            true
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        post(router, &format!(r#"{{"keys":["{ALBUM}"]}}"#), true)
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database named mint_catalog_rs_test"]
async fn musicbrainz_tracklists_are_scoped_ordered_and_honest() {
    let url = std::env::var("MINT_CATALOG_RS_TEST_DATABASE_URL").expect("test database URL");
    let options = PgConnectOptions::from_str(&url).unwrap();
    assert_eq!(options.get_host(), "127.0.0.1");
    real_schema_tests::assert_fixture_database(options.get_database());
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&admin)
        .await
        .unwrap();
    let schema = format!("mint_catalog_rs_hydrate_{pid}");
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let fixture = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone().options([("search_path", schema.as_str())]))
        .await
        .unwrap();
    sqlx::raw_sql(real_schema_tests::BASELINE)
        .execute(&fixture)
        .await
        .unwrap();

    sqlx::raw_sql(r#"
        INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        SELECT 'musicbrainz:global:'||kind||':'||id, 'musicbrainz','musicbrainz',1,'global',
               kind,id,title,'Artist','Album',ARRAY[]::text[],'https://musicbrainz.org/'||id,title
        FROM (VALUES
          ('album','22222222-2222-4222-8222-222222222222','Album'),
          ('song','33333333-3333-4333-8333-333333333333','Zed'),
          ('song','44444444-4444-4444-8444-444444444444','Alpha')
        ) v(kind,id,title);
        INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        VALUES ('spotify:global:song:foreign','spotify','spotify',1,'global','song','foreign','Foreign','Artist','Album',ARRAY[]::text[],'','Foreign');
        INSERT INTO album_tracklists(album_key,expected) VALUES
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',3);
        INSERT INTO album_tracks(album_key,song_key,disc,position) VALUES
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222','musicbrainz:global:song:33333333-3333-4333-8333-333333333333',1,1),
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222','musicbrainz:global:song:44444444-4444-4444-8444-444444444444',1,2),
          ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222','spotify:global:song:foreign',1,3);
        INSERT INTO entity_annotations(key,metadata) VALUES
          ('musicbrainz:global:song:33333333-3333-4333-8333-333333333333','{"discovery_source":"musicbrainz_dump","duration_ms":123000}'),
          ('musicbrainz:global:song:44444444-4444-4444-8444-444444444444','{"discovery_source":"spotify","duration_ms":123000}');
    "#).execute(&fixture).await.unwrap();
    let read = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.options([
            ("search_path", schema.as_str()),
            ("default_transaction_read_only", "on"),
        ]))
        .await
        .unwrap();
    let mut state = AppState::new(None).unwrap();
    state.database = Some(read.clone());
    let router = app_with_tokens(state, None, Some(TOKEN.into())).unwrap();
    let missing = "musicbrainz:global:album:55555555-5555-4555-8555-555555555555";
    let body = format!(r#"{{"keys":["{ALBUM}","{ALBUM}","{missing}"],"wait_ms":100}}"#);
    let (status, result) = post(router.clone(), &body, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["missing"], serde_json::json!([missing]));
    assert_eq!(result["albums"].as_array().unwrap().len(), 1);
    let album = &result["albums"][0];
    assert_eq!(album["status"], "partial");
    assert_eq!(album["observed"], 2);
    assert_eq!(album["tracks"][0]["title"], "Zed");
    assert_eq!(album["tracks"][0]["duration_ms"], 123000);
    assert!(album["tracks"][1]["duration_ms"].is_null());
    assert_eq!(album["tracks"].as_array().unwrap().len(), 2);
    sqlx::query("DELETE FROM album_tracks WHERE song_key='spotify:global:song:foreign'")
        .execute(&fixture)
        .await
        .unwrap();
    sqlx::query("UPDATE album_tracklists SET expected=2 WHERE album_key=$1")
        .bind(ALBUM)
        .execute(&fixture)
        .await
        .unwrap();
    assert_eq!(
        post(router.clone(), &body, true).await.1["albums"][0]["status"],
        "partial"
    );
    let mut replacement = fixture.begin().await.unwrap();
    sqlx::query("UPDATE album_tracklists SET expected=1 WHERE album_key=$1")
        .bind(ALBUM)
        .execute(&mut *replacement)
        .await
        .unwrap();
    sqlx::query("DELETE FROM album_tracks WHERE album_key=$1 AND position=2")
        .bind(ALBUM)
        .execute(&mut *replacement)
        .await
        .unwrap();
    let before_commit = post(router.clone(), &body, true).await.1;
    assert_eq!(before_commit["albums"][0]["expected"], 2);
    assert_eq!(
        before_commit["albums"][0]["tracks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    replacement.rollback().await.unwrap();
    let after_rollback = post(router.clone(), &body, true).await.1;
    assert_eq!(after_rollback["albums"][0]["expected"], 2);
    assert_eq!(
        after_rollback["albums"][0]["tracks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut replacement = fixture.begin().await.unwrap();
    sqlx::query("UPDATE album_tracklists SET expected=1 WHERE album_key=$1")
        .bind(ALBUM)
        .execute(&mut *replacement)
        .await
        .unwrap();
    sqlx::query("DELETE FROM album_tracks WHERE album_key=$1 AND position=2")
        .bind(ALBUM)
        .execute(&mut *replacement)
        .await
        .unwrap();
    replacement.commit().await.unwrap();
    let after_commit = post(router.clone(), &body, true).await.1;
    assert_eq!(after_commit["albums"][0]["expected"], 1);
    assert_eq!(after_commit["albums"][0]["status"], "partial");
    assert_eq!(
        after_commit["albums"][0]["tracks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    sqlx::query("DELETE FROM album_tracklists WHERE album_key=$1")
        .bind(ALBUM)
        .execute(&fixture)
        .await
        .unwrap();
    assert_eq!(
        post(router.clone(), &body, true).await.1["albums"][0]["status"],
        "partial"
    );
    sqlx::raw_sql(r#"
        INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
        SELECT 'musicbrainz:global:song:'||id,'musicbrainz','musicbrainz',1,'global','song',
               id,'Extra','Artist','Album',ARRAY[]::text[],'','Extra'
        FROM (SELECT 'aaaaaaaa-aaaa-4aaa-8aaa-'||lpad(to_hex(n),12,'0') AS id
              FROM generate_series(1,201) n) s;
        INSERT INTO edges(source,target,relation)
        SELECT key,'musicbrainz:global:album:22222222-2222-4222-8222-222222222222','album'
        FROM entities WHERE provider_id LIKE 'aaaaaaaa-aaaa-4aaa-8aaa-%';
    "#).execute(&fixture).await.unwrap();
    let result = post(router, &body, true).await.1;
    assert_eq!(result["albums"][0]["status"], "partial");
    assert_eq!(result["albums"][0]["tracks_truncated"], true);
    assert_eq!(result["albums"][0]["tracks"].as_array().unwrap().len(), 200);
    read.close().await;
    fixture.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated disposable PostgreSQL database"]
async fn published_mirror_tracks_flow_through_hydration() {
    use crate::{mirror_snapshot, tracklist_evidence};
    use uuid::Uuid;

    let fixture = real_schema_tests::IsolatedMirrorDatabase::create().await;
    let options = fixture.options.clone();
    let outcome = tokio::spawn(async move {
        let pool = PgPoolOptions::new().max_connections(4).connect_with(options).await.unwrap();
        crate::bootstrap::migrate(&pool).await.unwrap();
        sqlx::raw_sql(r#"
            CREATE SCHEMA musicbrainz;
            CREATE TABLE musicbrainz.replication_control(id int,current_schema_sequence int,current_replication_sequence int);
            CREATE TABLE musicbrainz.release_group(id int,gid uuid);
            CREATE TABLE musicbrainz.release(id int,gid uuid,release_group int);
            CREATE TABLE musicbrainz.medium(id int,gid uuid,release int,position int,track_count int);
            CREATE TABLE musicbrainz.recording(id int,gid uuid);
            CREATE TABLE musicbrainz.artist_credit(id int,name text);
            CREATE TABLE musicbrainz.track(id int,gid uuid,medium int,recording int,position int,
                is_data_track bool,name text,number text,artist_credit int,length int);
            INSERT INTO musicbrainz.replication_control VALUES (1,31,42);
            INSERT INTO musicbrainz.release_group VALUES (1,'22222222-2222-4222-8222-222222222222');
            INSERT INTO musicbrainz.release VALUES (1,'11111111-1111-4111-8111-111111111111',1);
            INSERT INTO musicbrainz.medium VALUES (1,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',1,1,2);
            INSERT INTO musicbrainz.recording VALUES
                (1,'33333333-3333-4333-8333-333333333333'),(2,'44444444-4444-4444-8444-444444444444');
            INSERT INTO musicbrainz.artist_credit VALUES (1,'Artist');
            INSERT INTO musicbrainz.track VALUES
                (1,'55555555-5555-4555-8555-555555555555',1,1,1,false,'First','1',1,120001),
                (2,'66666666-6666-4666-8666-666666666666',1,2,2,false,'Second','2',1,NULL);
            ALTER TABLE musicbrainz.release ADD COLUMN name text DEFAULT 'Release title',
                ADD COLUMN artist_credit int DEFAULT 1;
            ALTER TABLE musicbrainz.artist_credit ADD COLUMN artist_count smallint DEFAULT 1;
            CREATE TABLE musicbrainz.artist(id int,gid uuid);
            CREATE TABLE musicbrainz.artist_credit_name(artist_credit int,position smallint,artist int);
            INSERT INTO musicbrainz.artist VALUES (1,'99999999-9999-4999-8999-999999999999');
            INSERT INTO musicbrainz.artist_credit_name VALUES (1,0,1);
            INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
            SELECT 'musicbrainz:global:'||kind||':'||id,'musicbrainz','musicbrainz',1,'global',kind,id,
                   title,'Artist','Album',ARRAY[]::text[],
                   'https://musicbrainz.org/'||CASE WHEN kind='song' THEN 'recording/' ELSE 'release-group/' END||id,title
            FROM (VALUES
              ('album','22222222-2222-4222-8222-222222222222','Album'),
              ('song','33333333-3333-4333-8333-333333333333','First'),
              ('song','44444444-4444-4444-8444-444444444444','Second')
            ) v(kind,id,title);
            INSERT INTO album_tracklists(album_key,expected) VALUES
              ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',9);
            INSERT INTO album_tracks(album_key,song_key,disc,position) VALUES
              ('musicbrainz:global:album:22222222-2222-4222-8222-222222222222',
               'musicbrainz:global:song:33333333-3333-4333-8333-333333333333',1,1);
        "#).execute(&pool).await.unwrap();
        let group = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let release_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM entities WHERE key=$1")
            .bind(ALBUM).fetch_one(&pool).await.unwrap();
        let job = format!("mb-release:{ALBUM}:{release_id}:0");
        let token = Uuid::new_v4();
        sqlx::query(r#"INSERT INTO jobs(key,task,entity_key,country,kind,provider_id,source,host,lease_token,lease_until)
            VALUES ($1,'mb-release',$2,'global','album',$3,'musicbrainz','musicbrainz.org',$4,clock_timestamp()+interval '10 minutes')"#)
            .bind(&job).bind(ALBUM).bind(release_id.to_string()).bind(token).execute(&pool).await.unwrap();
        let lease = tracklist_evidence::ReleaseLease { release_group_id: group, release_id, album_revision: revision, token };
        let observation = tracklist_evidence::read_mirror_release_for_lease(&pool, &lease).await.unwrap().unwrap();
        assert!(mirror_snapshot::publish(&pool, &lease, &observation).await.unwrap());
        let mut state = AppState::new(None).unwrap();
        state.database = Some(pool.clone());
        let router = app_with_tokens(state, None, Some(TOKEN.into())).unwrap();
        let body = format!(r#"{{"keys":["{ALBUM}"]}}"#);
        let (status, result) = post(router.clone(), &body, true).await;
        assert_eq!(status, StatusCode::OK);
        let album = &result["albums"][0];
        assert_eq!(album["status"], "complete");
        assert_eq!(album["expected"], 2);
        assert_eq!(album["release_id"], release_id.to_string());
        assert_eq!(album["replication_sequence"], 42);
        assert_eq!(album["release_title"], "Release title");
        assert_eq!(album["release_artist_id"], "99999999-9999-4999-8999-999999999999");
        assert_eq!(album["artist_identity_status"], "verified");
        assert_eq!(album["tracks"][0]["track_artist_id"], album["release_artist_id"]);
        assert_eq!(album["tracks"][0]["track_artist_identity_status"], "verified");
        assert_eq!(album["tracks"][0]["track_id"], "55555555-5555-4555-8555-555555555555");
        assert_eq!(album["tracks"][0]["medium_id"], "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
        assert_eq!(album["tracks"][0]["duration_ms"], 120001);
        assert_eq!(album["tracks"][1]["title"], "Second");
        let generation = album["generation"].as_str().unwrap().to_owned();
        let one = format!(r#"{{"keys":["{ALBUM}"],"limit":1}}"#);
        let first = post(router.clone(), &one, true).await.1;
        assert_eq!(first["albums"][0]["generation"], generation);
        assert_eq!(first["albums"][0]["status"], "partial");
        assert_eq!(first["albums"][0]["next_offset"], 1);
        let second_body = format!(r#"{{"keys":["{ALBUM}"],"limit":1,"generation":"{generation}","offset":1}}"#);
        let second = post(router.clone(), &second_body, true).await;
        assert_eq!(second.0, StatusCode::OK);
        assert_eq!(second.1["albums"][0]["offset"], 1);
        assert_eq!(second.1["albums"][0]["tracks"][0]["title"], "Second");
        assert!(second.1["albums"][0]["next_offset"].is_null());
        let replay = format!(r#"{{"keys":["{ALBUM}"],"generation":"{generation}","offset":0}}"#);
        assert_eq!(post(router.clone(), &replay, true).await.0, StatusCode::OK);
        let invalid = format!(r#"{{"keys":["{ALBUM}"],"generation":"{generation}"}}"#);
        assert_eq!(post(router.clone(), &invalid, true).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        let out_of_range = format!(r#"{{"keys":["{ALBUM}"],"generation":"{generation}","offset":2}}"#);
        assert_eq!(post(router.clone(), &out_of_range, true).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(post(router.clone(), &body, false).await.0, StatusCode::UNAUTHORIZED);
        sqlx::query("UPDATE entities SET origin='apple' WHERE provider_id='44444444-4444-4444-8444-444444444444'")
            .execute(&pool).await.unwrap();
        assert_eq!(post(router.clone(), &body, true).await.1["albums"][0]["status"], "partial");
        sqlx::query("UPDATE entities SET origin='musicbrainz' WHERE provider_id='44444444-4444-4444-8444-444444444444'")
            .execute(&pool).await.unwrap();
        sqlx::query("UPDATE catalog_rs_mirror_occurrences SET title='FIRST' WHERE generation=$1 AND position=2")
            .bind(token).execute(&pool).await.unwrap();
        assert_eq!(post(router.clone(), &second_body, true).await.0, StatusCode::CONFLICT);
        assert_eq!(post(router.clone(), &body, true).await.1["albums"][0]["status"], "partial");
        sqlx::query("UPDATE catalog_rs_mirror_occurrences SET title='Second' WHERE generation=$1 AND position=2")
            .bind(token).execute(&pool).await.unwrap();

        sqlx::raw_sql(r#"
            UPDATE musicbrainz.replication_control SET current_replication_sequence=43;
            UPDATE musicbrainz.medium SET track_count=3;
            INSERT INTO musicbrainz.track VALUES
              (3,'77777777-7777-4777-8777-777777777777',1,1,0,false,'Prelude','0',1,NULL);
            INSERT INTO musicbrainz.artist VALUES (2,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaab');
            INSERT INTO musicbrainz.artist_credit_name VALUES (1,1,2);
            UPDATE musicbrainz.artist_credit SET artist_count=2 WHERE id=1;
        "#).execute(&pool).await.unwrap();
        let next_token = Uuid::new_v4();
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1").bind(&job).bind(next_token).execute(&pool).await.unwrap();
        let next = tracklist_evidence::ReleaseLease { token: next_token, ..lease };
        let observation = tracklist_evidence::read_mirror_release_for_lease(&pool, &next).await.unwrap().unwrap();
        assert!(mirror_snapshot::publish(&pool, &next, &observation).await.unwrap());
        assert_eq!(post(router.clone(), &replay, true).await.0, StatusCode::CONFLICT);
        let result = post(router.clone(), &body, true).await.1;
        let album = &result["albums"][0];
        assert_eq!(album["status"], "partial");
        assert_eq!(album["observed"], 3);
        assert_eq!(album["tracks"][0]["position"], 0);
        assert_eq!(album["tracks"][0]["is_pregap"], true);
        assert_eq!(album["tracks"][0]["provider_id"], album["tracks"][1]["provider_id"]);
        assert_ne!(album["tracks"][0]["track_id"], album["tracks"][1]["track_id"]);
        assert_eq!(album["tracks"][0]["number"], "0");
        assert_eq!(album["artist_identity_status"], "ambiguous");
        assert!(album["release_artist_id"].is_null());
        assert_eq!(album["tracks"][0]["track_artist_identity_status"], "ambiguous");
        assert!(album["tracks"][0]["track_artist_id"].is_null());
        sqlx::query("UPDATE catalog_rs_mirror_occurrences SET is_data_track=true WHERE generation=$1 AND position=2")
            .bind(next_token).execute(&pool).await.unwrap();
        let flagged = post(router.clone(), &body, true).await.1;
        assert_eq!(flagged["albums"][0]["tracks"][2]["is_data_track"], true);
        sqlx::query("UPDATE catalog_rs_mirror_occurrences SET is_data_track=false WHERE generation=$1 AND position=2")
            .bind(next_token).execute(&pool).await.unwrap();

        sqlx::query("UPDATE catalog_rs_mirror_media SET track_count=4 WHERE generation=$1")
            .bind(next_token).execute(&pool).await.unwrap();
        assert_eq!(post(router.clone(), &body, true).await.0, StatusCode::SERVICE_UNAVAILABLE);
        sqlx::query("UPDATE catalog_rs_mirror_media SET track_count=3 WHERE generation=$1")
            .bind(next_token).execute(&pool).await.unwrap();
        sqlx::raw_sql(r#"
            UPDATE musicbrainz.replication_control SET current_replication_sequence=44;
            DELETE FROM musicbrainz.artist_credit_name WHERE position=1;
            UPDATE musicbrainz.artist_credit SET artist_count=1 WHERE id=1;
            DELETE FROM musicbrainz.track WHERE position=0;
            UPDATE musicbrainz.medium SET track_count=202;
            INSERT INTO musicbrainz.track
            SELECT n,md5(n::text)::uuid,1,1,n,false,'Extra','x',1,NULL FROM generate_series(3,202) n;
        "#).execute(&pool).await.unwrap();
        let large_token = Uuid::new_v4();
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1").bind(&job).bind(large_token).execute(&pool).await.unwrap();
        let large = tracklist_evidence::ReleaseLease { token: large_token, ..next };
        let observation = tracklist_evidence::read_mirror_release_for_lease(&pool, &large).await.unwrap().unwrap();
        assert!(mirror_snapshot::publish(&pool, &large, &observation).await.unwrap());
        let result = post(router.clone(), &body, true).await.1;
        assert_eq!(result["albums"][0]["status"], "partial");
        assert_eq!(result["albums"][0]["observed"], 202);
        assert_eq!(result["albums"][0]["tracks_truncated"], true);
        assert_eq!(result["albums"][0]["tracks"].as_array().unwrap().len(), 32);
        let generation = result["albums"][0]["generation"].as_str().unwrap();
        let mut offset = 32;
        let mut total = 32;
        while offset < 202 {
            let page_body = format!(r#"{{"keys":["{ALBUM}"],"generation":"{generation}","offset":{offset}}}"#);
            let page = post(router.clone(), &page_body, true).await;
            assert_eq!(page.0, StatusCode::OK);
            let album = &page.1["albums"][0];
            assert_eq!(album["generation"], generation);
            assert_eq!(album["offset"], offset);
            total += album["tracks"].as_array().unwrap().len();
            offset = album["next_offset"].as_u64().map(|n| n as usize).unwrap_or(202);
        }
        assert_eq!(total, 202);
        sqlx::query("UPDATE entities SET revision=revision+1 WHERE key=$1").bind(ALBUM).execute(&pool).await.unwrap();
        let stale_page = format!(r#"{{"keys":["{ALBUM}"],"generation":"{generation}","offset":0}}"#);
        assert_eq!(post(router.clone(), &stale_page, true).await.0, StatusCode::CONFLICT);
        let stale = post(router, &body, true).await.1;
        assert_eq!(stale["albums"][0]["status"], "partial");
        assert_eq!(stale["albums"][0]["expected"], 9);
        assert!(stale["albums"][0].get("release_id").is_none());
        let preserved: i64 = sqlx::query_scalar("SELECT count(*) FROM album_tracks WHERE album_key=$1")
            .bind(ALBUM).fetch_one(&pool).await.unwrap();
        assert_eq!(preserved, 1);
        pool.close().await;
    }).await;
    fixture.cleanup().await;
    outcome.unwrap();
}
