use anyhow::{ensure, Context, Result};
use futures_util::FutureExt;
use mint_native_api::collection_store::{
    collection_detail, collection_detail_page, create_collection, create_collection_in,
    mutate_collection, mutate_collection_in,
};
use mint_native_api::song_sort::SongSort;
use serde_json::{json, Value};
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
        "invalid collection test database target"
    );
    Ok(url)
}

#[test]
fn url_is_strictly_local() {
    for bad in [
        "postgres://u:p@localhost/mint_library_test",
        "postgres://u:p@127.1/mint_library_test",
        "postgres://u:p@127.0.0.1/mint_library_test_other",
        "postgres://u:p@127.0.0.1/mint_library_test?host=remote",
        "postgres://u:p@127.0.0.1/mint_library_test#fragment",
        "postgres://u:p@127.0.0.1.evil/mint_library_test",
    ] {
        assert!(test_url(bad).is_err());
    }
    assert!(test_url("postgres://u:p@127.0.0.1/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

fn uid(v: &Value) -> Uuid {
    Uuid::parse_str(v.as_str().unwrap()).unwrap()
}
async fn upload_privacy(pool: &PgPool) -> Result<()> {
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('private-list-owner@example.invalid','Owner','x'),('private-list-editor@example.invalid','Editor','x') RETURNING id").fetch_all(pool).await?;
    let (owner, editor) = (users[0], users[1]);
    let private: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage) VALUES ('Private','Artist','upload','ready') RETURNING id").fetch_one(pool).await?;
    let shared: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage) VALUES ('Shared','Artist','cobalt','ready') RETURNING id").fetch_one(pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')")
        .bind(owner)
        .bind(private)
        .execute(pool)
        .await?;
    let created = create_collection(
        pool,
        owner,
        json!({"title":"Private mix","trackIds":[private,shared,private]}),
    )
    .await?;
    let id = uid(&created["id"]);
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,true)")
        .bind(id)
        .bind(editor)
        .execute(pool)
        .await?;
    assert_eq!(
        collection_detail(pool, owner, id).await?["entries"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let detail = collection_detail(pool, editor, id).await?;
    assert_eq!(detail["entries"].as_array().unwrap().len(), 1);
    assert_eq!(detail["entries"][0]["track"]["id"], shared.to_string());
    assert_eq!(
        create_collection(pool, editor, json!({"title":"Denied","trackIds":[private]}))
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        mutate_collection(
            pool,
            editor,
            id,
            json!({"action":"append","revision":1,"trackIds":[private]})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    Ok(())
}
/// A song moved by its new neighbour, and the same playlist listed in other orders.
async fn move_and_sort(pool: &PgPool) -> Result<()> {
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('collections-move@example.invalid','Mover','x') RETURNING id").fetch_one(pool).await?;
    let tracks: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage) VALUES ('b','Zed',NULL,'ready'),('C','alpha','Two','ready'),('a','Mid','one','ready'),('d','Alpha','One','ready') RETURNING id").fetch_all(pool).await?;
    let id = uid(&create_collection(
        pool,
        owner,
        json!({"title":"Moves","trackIds":&tracks[..3]}),
    )
    .await?["id"]);
    // Later, so it is the newest.
    mutate_collection(
        pool,
        owner,
        id,
        json!({"action":"append","revision":1,"trackIds":[tracks[3]]}),
    )
    .await?;
    async fn titles(
        pool: &PgPool,
        owner: Uuid,
        id: Uuid,
        sort: Option<SongSort>,
    ) -> Result<(String, Vec<Uuid>)> {
        let detail = collection_detail_page(pool, owner, id, Some(0), sort).await?;
        let entries = detail["entries"].as_array().unwrap();
        Ok((
            entries
                .iter()
                .map(|e| e["track"]["title"].as_str().unwrap())
                .collect(),
            entries.iter().map(|e| uid(&e["entryId"])).collect(),
        ))
    }
    let (order, e) = titles(pool, owner, id, None).await?;
    assert_eq!(order, "bCad");
    for (sort, expected) in [
        (SongSort::Title, "abCd"),
        (SongSort::Artist, "dCab"),
        (SongSort::Album, "daCb"),
        (SongSort::Recent, "daCb"),
    ] {
        assert_eq!(
            titles(pool, owner, id, Some(sort)).await?.0,
            expected,
            "{sort:?}"
        );
    }
    // Gaps and equal positions must not matter.
    sqlx::query("UPDATE music_entries SET position=position/2*7 WHERE collection_id=$1")
        .bind(id)
        .execute(pool)
        .await?;
    let mut now = titles(pool, owner, id, None).await?.1;
    for (revision, (entry, side, neighbor)) in [
        (e[3], "before", e[0]),
        (e[0], "after", e[2]),
        (e[2], "before", e[1]),
        (e[3], "after", e[2]),
    ]
    .into_iter()
    .enumerate()
    {
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"move","revision":revision+2,"entryId":entry,side:neighbor}),
        )
        .await?;
        now.retain(|other| *other != entry);
        let at = now.iter().position(|other| *other == neighbor).unwrap();
        now.insert(at + usize::from(side == "after"), entry);
        assert_eq!(titles(pool, owner, id, None).await?.1, now);
    }
    for (entry, neighbor, status) in [
        (e[0], e[0], 400),
        (e[0], Uuid::nil(), 404),
        (Uuid::nil(), e[0], 404),
    ] {
        assert_eq!(
            mutate_collection(
                pool,
                owner,
                id,
                json!({"action":"move","revision":6,"entryId":entry,"before":neighbor})
            )
            .await
            .unwrap_err()
            .status,
            status
        );
    }
    Ok(())
}
async fn exercise(pool: &PgPool) -> Result<()> {
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('collections-a@example.invalid','Owner','x'),('collections-b@example.invalid','Editor','x'),('collections-c@example.invalid','Invitee','x'),('collections-d@example.invalid','Other','x') RETURNING id").fetch_all(pool).await?;
    let (owner, editor, invitee, other) = (users[0], users[1], users[2], users[3]);
    let tracks: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,artwork_url,stage) VALUES ('First','Artist','https://example.invalid/a','ready'),('Second','Artist',NULL,'queued') RETURNING id").fetch_all(pool).await?;
    let (a, b) = (tracks[0], tracks[1]);
    let created =
        create_collection(pool, owner, json!({"title":"  List  ","trackIds":[a,a,b]})).await?;
    let id = uid(&created["id"]);
    assert_eq!(created["title"], "List");
    assert_eq!(created["description"], "");
    assert_eq!(created["revision"], 1);
    assert!(created["rules"].is_null());
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES ($1,$2,true),($1,$3,false)").bind(id).bind(editor).bind(invitee).execute(pool).await?;
    let d = collection_detail(pool, owner, id).await?;
    assert_eq!(d["role"], "owner");
    assert_eq!(d["collaborators"].as_array().unwrap().len(), 2);
    let entries = d["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["track"]["id"], a.to_string());
    assert_eq!(
        entries[0]["track"]["artworkUrl"],
        format!("/api/artwork/{a}")
    );
    assert_eq!(entries[2]["track"]["artworkUrl"], "");
    assert_ne!(entries[0]["entryId"], entries[1]["entryId"]);
    let e: Vec<Uuid> = entries.iter().map(|x| uid(&x["entryId"])).collect();
    assert_eq!(
        collection_detail(pool, editor, id).await?["collaborators"],
        json!([])
    );
    assert_eq!(
        collection_detail(pool, invitee, id)
            .await
            .unwrap_err()
            .status,
        404
    );
    assert_eq!(
        collection_detail(pool, other, id).await.unwrap_err().status,
        404
    );
    assert_eq!(
        mutate_collection(pool, editor, id, json!({"action":"delete","revision":1}))
            .await
            .unwrap_err()
            .status,
        403
    );
    assert_eq!(
        mutate_collection(
            pool,
            editor,
            id,
            json!({"action":"append","revision":1,"trackIds":[Uuid::nil()]})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert_eq!(
        create_collection(
            pool,
            owner,
            json!({"title":"large","trackIds":vec![a;1001]})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    let full = create_collection(pool, owner, json!({"title":"full"})).await?;
    let full_id = uid(&full["id"]);
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) SELECT $1,$2,n FROM generate_series(0,4999) AS n")
        .bind(full_id).bind(a).execute(pool).await?;
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            full_id,
            json!({"action":"append","revision":1,"trackIds":[b]})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT revision FROM music_collections WHERE id=$1")
            .bind(full_id)
            .fetch_one(pool)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_entries WHERE collection_id=$1")
            .bind(full_id)
            .fetch_one(pool)
            .await?,
        5000
    );
    assert_eq!(
        collection_detail(pool, owner, full_id).await?["entries"]
            .as_array()
            .unwrap()
            .len(),
        5000
    );
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,5000)")
        .bind(full_id)
        .bind(a)
        .execute(pool)
        .await?;
    assert_eq!(
        collection_detail(pool, owner, full_id)
            .await
            .unwrap_err()
            .status,
        503
    );
    assert_eq!(collection_detail(pool, owner, id).await?["revision"], 1);
    assert_eq!(
        mutate_collection(
            pool,
            editor,
            id,
            json!({"action":"reorder","revision":1,"entryIds":[e[0],e[0],e[2]]})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    mutate_collection(
        pool,
        editor,
        id,
        json!({"action":"reorder","revision":1,"entryIds":[e[2],e[0],e[1]]}),
    )
    .await?;
    let ordered = collection_detail(pool, owner, id).await?;
    assert_eq!(ordered["entries"][0]["entryId"], e[2].to_string());
    assert_eq!(ordered["entries"][2]["entryId"], e[1].to_string());
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"remove","revision":1,"entryId":e[0]})
        )
        .await
        .unwrap_err()
        .status,
        409
    );
    mutate_collection(
        pool,
        owner,
        id,
        json!({"action":"remove","revision":2,"entryId":e[0]}),
    )
    .await?;
    mutate_collection(
        pool,
        editor,
        id,
        json!({"action":"append","revision":3,"trackIds":[a,b]}),
    )
    .await?;
    mutate_collection(pool,owner,id,json!({"action":"update","revision":4,"title":" New ","description":"desc","artworkUrl":"https://example.invalid/a"})).await?;
    let d = collection_detail(pool, owner, id).await?;
    assert_eq!(
        (
            d["title"].as_str().unwrap(),
            d["description"].as_str().unwrap(),
            d["revision"].as_i64().unwrap()
        ),
        ("New", "desc", 5)
    );
    assert_eq!(d["entries"].as_array().unwrap().len(), 4);
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"update","revision":5,"rules":{}})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"invite","revision":5,"email":"x@example.invalid"})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert_eq!(
        create_collection(pool, owner, json!({"title":"bad","sourceCollectionId":id}))
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        create_collection(pool, owner, json!({"title":"bad","rules":{}}))
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        create_collection(pool, owner, json!({"title":"bad","trackIds":[Uuid::nil()]}))
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        create_collection(pool, owner, json!({"title":" ".repeat(4)}))
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"update","revision":5,"artworkUrl":"file:///x"})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    // Two writers on the same revision cannot both win.
    let (x, y) = tokio::join!(
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"update","revision":5,"title":"X"})
        ),
        mutate_collection(
            pool,
            editor,
            id,
            json!({"action":"update","revision":5,"title":"Y"})
        )
    );
    assert_eq!(usize::from(x.is_ok()) + usize::from(y.is_ok()), 1);
    assert_eq!(x.err().or_else(|| y.err()).unwrap().status, 409);
    let mut revoke = pool.begin().await?;
    sqlx::query("SELECT id FROM music_collections WHERE id=$1 FOR UPDATE")
        .bind(id)
        .execute(&mut *revoke)
        .await?;
    sqlx::query("UPDATE music_members SET accepted=false WHERE collection_id=$1 AND user_id=$2")
        .bind(id)
        .bind(editor)
        .execute(&mut *revoke)
        .await?;
    let concurrent_pool = pool.clone();
    let pending = tokio::spawn(async move {
        mutate_collection(
            &concurrent_pool,
            editor,
            id,
            json!({"action":"update","revision":6,"title":"No"}),
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!pending.is_finished());
    revoke.commit().await?;
    assert_eq!(pending.await?.unwrap_err().status, 404);
    assert_eq!(
        mutate_collection(
            pool,
            editor,
            id,
            json!({"action":"update","revision":6,"title":"No"})
        )
        .await
        .unwrap_err()
        .status,
        404
    );
    let smart: Uuid = sqlx::query_scalar(
        "INSERT INTO music_collections(owner_id,title,rules) VALUES ($1,'Smart','{}') RETURNING id",
    )
    .bind(owner)
    .fetch_one(pool)
    .await?;
    assert_eq!(
        collection_detail(pool, owner, smart)
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            smart,
            json!({"action":"update","revision":1,"rules":null})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert_eq!(
        mutate_collection(
            pool,
            owner,
            smart,
            json!({"action":"append","revision":1,"trackIds":[a]})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    mutate_collection(
        pool,
        owner,
        smart,
        json!({"action":"update","revision":1,"title":"Smart renamed"}),
    )
    .await?;
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT rules IS NOT NULL FROM music_collections WHERE id=$1"
        )
        .bind(smart)
        .fetch_one(pool)
        .await?
    );
    mutate_collection(pool, owner, id, json!({"action":"delete","revision":6})).await?;
    assert_eq!(
        collection_detail(pool, owner, id).await.unwrap_err().status,
        404
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_entries WHERE collection_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        0
    );
    Ok(())
}

async fn exercise_hardening(pool: &PgPool) -> Result<()> {
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('hardening@example.invalid','Owner','x') RETURNING id").fetch_one(pool).await?;
    let track: Uuid = sqlx::query_scalar(
        "INSERT INTO tracks(title,artist) VALUES ('Song','Artist') RETURNING id",
    )
    .fetch_one(pool)
    .await?;
    let record =
        create_collection(pool, owner, json!({"title":"Limits","trackIds":[track]})).await?;
    let id = uid(&record["id"]);
    for progress in ["NaN", "Infinity", "-Infinity"] {
        sqlx::query("UPDATE tracks SET progress=$2::real WHERE id=$1")
            .bind(track)
            .bind(progress)
            .execute(pool)
            .await?;
        assert_eq!(
            collection_detail(pool, owner, id).await.unwrap_err().status,
            503
        );
    }
    sqlx::query("UPDATE tracks SET progress=0,title=repeat('a',16385) WHERE id=$1")
        .bind(track)
        .execute(pool)
        .await?;
    assert_eq!(
        collection_detail(pool, owner, id).await.unwrap_err().status,
        503
    );
    sqlx::query("UPDATE tracks SET title=repeat('a',16384) WHERE id=$1")
        .bind(track)
        .execute(pool)
        .await?;
    assert!(collection_detail(pool, owner, id).await.is_ok());
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) SELECT $1,$2,n FROM generate_series(1,512) n")
        .bind(id).bind(track).execute(pool).await?;
    assert_eq!(
        collection_detail(pool, owner, id).await.unwrap_err().status,
        503
    );
    sqlx::query("DELETE FROM music_entries WHERE collection_id=$1 AND position>0")
        .bind(id)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE tracks SET title='Song' WHERE id=$1")
        .bind(track)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE music_collections SET description=repeat('a',16385) WHERE id=$1")
        .bind(id)
        .execute(pool)
        .await?;
    assert_eq!(
        collection_detail(pool, owner, id).await.unwrap_err().status,
        503
    );
    // Oversized legacy text must not prevent a supported edit from repairing it.
    mutate_collection(
        pool,
        owner,
        id,
        json!({"action":"update","revision":1,"description":"fixed"}),
    )
    .await?;
    sqlx::query("INSERT INTO users(email,name,password_hash) SELECT 'limit-'||n||'@example.invalid','Member','x' FROM generate_series(1,1001) n").execute(pool).await?;
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) SELECT $1,id,true FROM users WHERE email LIKE 'limit-%@example.invalid' AND email <> 'limit-1001@example.invalid'")
        .bind(id).execute(pool).await?;
    assert_eq!(
        collection_detail(pool, owner, id).await?["collaborators"]
            .as_array()
            .unwrap()
            .len(),
        1000
    );
    sqlx::query("UPDATE users SET name=repeat('a',16385) WHERE email='limit-1@example.invalid'")
        .execute(pool)
        .await?;
    assert_eq!(
        collection_detail(pool, owner, id).await.unwrap_err().status,
        503
    );
    sqlx::query("UPDATE users SET name='Member' WHERE email='limit-1@example.invalid'")
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) SELECT $1,id,true FROM users WHERE email='limit-1001@example.invalid'")
        .bind(id).execute(pool).await?;
    assert_eq!(
        collection_detail(pool, owner, id).await.unwrap_err().status,
        503
    );
    // A locked table blocks all three paths; PostgreSQL's local lock limit must release them.
    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE music_collections IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let started = std::time::Instant::now();
    let (detail, create, edit) = tokio::join!(
        collection_detail(pool, owner, id),
        create_collection(pool, owner, json!({"title":"blocked"})),
        mutate_collection(
            pool,
            owner,
            id,
            json!({"action":"update","revision":2,"title":"blocked"})
        )
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(12));
    assert_eq!(detail.unwrap_err().status, 503);
    assert_eq!(create.unwrap_err().status, 503);
    assert_eq!(edit.unwrap_err().status, 503);
    blocker.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT revision FROM music_collections WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM music_collections WHERE title='blocked'"
        )
        .fetch_one(pool)
        .await?,
        0
    );
    Ok(())
}

async fn exercise_caller_transaction(pool: &PgPool) -> Result<()> {
    let owner: Uuid = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('transaction@example.invalid','Owner','x') RETURNING id")
        .fetch_one(pool).await?;
    let track: Uuid = sqlx::query_scalar(
        "INSERT INTO tracks(title,artist) VALUES ('Guard song','Artist') RETURNING id",
    )
    .fetch_one(pool)
    .await?;
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES ('guard-session',$1,now()+interval '1 hour')")
        .bind(owner).execute(pool).await?;

    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR SHARE")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT id FROM sessions WHERE id='guard-session' FOR SHARE")
        .execute(&mut *tx)
        .await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await?;
    let created = create_collection_in(
        &mut tx,
        owner,
        json!({"title":"Rollback","trackIds":[track]}),
    )
    .await?;
    let rolled_id = uid(&created["id"]);
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await?,
        pid
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_collections WHERE id=$1")
            .bind(rolled_id)
            .fetch_one(pool)
            .await?,
        0
    );
    tx.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_entries WHERE collection_id=$1")
            .bind(rolled_id)
            .fetch_one(pool)
            .await?,
        0
    );

    let created =
        create_collection(pool, owner, json!({"title":"Original","trackIds":[track]})).await?;
    let id = uid(&created["id"]);
    let mut tx = pool.begin().await?;
    mutate_collection_in(
        &mut tx,
        owner,
        id,
        json!({"action":"append","revision":1,"trackIds":[track]}),
    )
    .await?;
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT revision FROM music_collections WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        1
    );
    tx.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_entries WHERE collection_id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT revision FROM music_collections WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        1
    );

    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR SHARE")
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT id FROM sessions WHERE id='guard-session' FOR SHARE")
        .execute(&mut *tx)
        .await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await?;
    mutate_collection_in(
        &mut tx,
        owner,
        id,
        json!({"action":"update","revision":1,"title":"Committed"}),
    )
    .await?;
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await?,
        pid
    );
    for query in [
        "SELECT id FROM users WHERE id=$1 FOR UPDATE NOWAIT",
        "SELECT id FROM sessions WHERE id='guard-session' AND user_id=$1 FOR UPDATE NOWAIT",
    ] {
        let err = sqlx::query(query)
            .bind(owner)
            .fetch_one(pool)
            .await
            .unwrap_err();
        assert_eq!(
            err.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("55P03")
        );
    }
    tx.commit().await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT title FROM music_collections WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        "Committed"
    );
    let mut probe = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE NOWAIT")
        .bind(owner)
        .execute(&mut *probe)
        .await?;
    sqlx::query("SELECT id FROM sessions WHERE id='guard-session' FOR UPDATE NOWAIT")
        .execute(&mut *probe)
        .await?;
    probe.rollback().await?;

    sqlx::query("UPDATE music_collections SET revision=2147483647 WHERE id=$1")
        .bind(id)
        .execute(pool)
        .await?;
    let mut tx = pool.begin().await?;
    assert_eq!(
        mutate_collection_in(
            &mut tx,
            owner,
            id,
            json!({"action":"update","revision":2147483647i64,"title":"Must roll back"})
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    tx.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT title FROM music_collections WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?,
        "Committed"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires API_TEST_DATABASE_URL and CREATE DATABASE privileges"]
async fn real_collection_contract() -> Result<()> {
    let input =
        std::env::var("API_TEST_DATABASE_URL").context("API_TEST_DATABASE_URL is required")?;
    let mut url = test_url(&input)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to collection test database"))?;
    let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(&admin)
        .await?;
    let db = format!("mint_collection_{}", nonce.simple());
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    url.set_path(&db);
    let result = std::panic::AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to isolated collection test database"))?;
        let result = async {
            migrate(&pool).await?;
            move_and_sort(&pool).await?;
            exercise(&pool).await?;
            upload_privacy(&pool).await?;
            exercise_hardening(&pool).await?;
            exercise_caller_transaction(&pool).await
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
    cleanup.context("failed to drop isolated collection test database")?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
