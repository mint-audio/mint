#[allow(dead_code)]
#[path = "../src/local_track.rs"]
mod local_track;
#[allow(dead_code)]
#[path = "../src/discovery.rs"]
mod discovery;
#[allow(dead_code)]
#[path = "../src/recommend.rs"]
mod recommend;
#[allow(dead_code)]
#[path = "../src/taste.rs"]
mod taste;
#[path = "../src/playback_queue.rs"]
mod playback_queue;
#[allow(dead_code)]
#[path = "../src/song_sort.rs"]
mod song_sort;

use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::FutureExt;
use playback_queue::{open_queue, open_queue_in, queue_page, QueueOpen};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::path::Path;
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
        "invalid queue test database target"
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
    ] {
        assert!(test_url(bad).is_err());
    }
    assert!(test_url("postgres://u:p@127.0.0.1/mint_library_test").is_ok());
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

fn input(shuffle: bool, track: Option<Uuid>) -> QueueOpen {
    serde_json::from_value(
        serde_json::json!({"collection":{"kind":"library"},"shuffle":shuffle,"trackId":track}),
    )
    .unwrap()
}

async fn upload_privacy(pool: &PgPool) -> Result<()> {
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('private-queue-owner@example.invalid','Owner','x'),('private-queue-other@example.invalid','Other','x') RETURNING id").fetch_all(pool).await?;
    let (owner, other) = (users[0], users[1]);
    let private: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage,existing_library_key,existing_file_path) VALUES ('Private','Queue privacy artist','upload','ready','mint-fs:private-queue.mp3','/synthetic/music/private-queue.mp3') RETURNING id").fetch_one(pool).await?;
    let shared: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,source,stage,existing_library_key,existing_file_path) VALUES ('Shared','Queue privacy artist','cobalt','ready','mint-fs:shared-queue.mp3','/synthetic/music/shared-queue.mp3') RETURNING id").fetch_one(pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')")
        .bind(owner)
        .bind(private)
        .execute(pool)
        .await?;
    let artist = format!("ar_{}", URL_SAFE_NO_PAD.encode("Queue privacy artist"));
    let request = || {
        serde_json::from_value(
            serde_json::json!({"collection":{"kind":"artist","id":artist},"shuffle":false}),
        )
        .unwrap()
    };
    let root = Path::new("/synthetic/music");
    let own = open_queue(pool, owner, root, None, request()).await?;
    let other_page = open_queue(pool, other, root, None, request()).await?;
    assert_eq!(own.context.total, 2);
    assert_eq!(other_page.context.total, 1);
    assert_eq!(other_page.items[0].id, shared);
    sqlx::query("DELETE FROM user_tracks WHERE user_id=$1 AND track_id=$2")
        .bind(owner)
        .bind(private)
        .execute(pool)
        .await?;
    assert_eq!(
        queue_page(pool, owner, root, None, own.context.id, 0)
            .await
            .unwrap_err()
            .status,
        409
    );
    Ok(())
}

async fn exercise_caller_transaction(pool: &PgPool, user: Uuid, selected: Uuid) -> Result<()> {
    let root = Path::new("/synthetic/music");
    let expired: Uuid = sqlx::query_scalar(
        "INSERT INTO playback_queues(user_id, shuffled, expires_at) VALUES ($1, false, now() - interval '1 day') RETURNING id",
    )
    .bind(user)
    .fetch_one(pool)
    .await?;

    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
    let page = open_queue_in(&mut tx, user, root, None, input(false, Some(selected))).await?;
    assert_eq!((page.context.total, page.context.position), (125, 104));
    assert_eq!(page.items[20].id, selected);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues WHERE id=$1")
            .bind(page.context.id)
            .fetch_one(pool)
            .await?,
        0
    );
    tx.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues WHERE id=$1")
            .bind(expired)
            .fetch_one(pool)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queue_entries")
            .fetch_one(pool)
            .await?,
        0
    );

    let mut tx = pool.begin().await?;
    let missing: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(
        open_queue_in(&mut tx, user, root, None, input(false, Some(missing)))
            .await
            .unwrap_err()
            .status,
        409
    );
    tx.rollback().await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues")
            .fetch_one(pool)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queue_entries")
            .fetch_one(pool)
            .await?,
        0
    );

    let mut tx = pool.begin().await?;
    let page = open_queue_in(&mut tx, user, root, None, input(false, Some(selected))).await?;
    tx.commit().await?;
    let persisted = queue_page(pool, user, root, None, page.context.id, 104).await?;
    assert_eq!(
        (persisted.context.total, persisted.context.position),
        (125, 104)
    );
    assert_eq!(persisted.items[20].id, selected);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues WHERE id=$1")
            .bind(expired)
            .fetch_one(pool)
            .await?,
        0
    );
    sqlx::query("DELETE FROM playback_queues WHERE id=$1")
        .bind(page.context.id)
        .execute(pool)
        .await?;
    Ok(())
}

async fn exercise(pool: &PgPool) -> Result<()> {
    let root = Path::new("/synthetic/music");
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('queue-a@example.invalid','A','x'),('queue-b@example.invalid','B','x') RETURNING id").fetch_all(pool).await?;
    let (a, b) = (users[0], users[1]);
    let empty = open_queue(pool, a, root, None, input(false, None))
        .await
        .unwrap_err();
    assert_eq!(empty.status, 400);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues")
            .fetch_one(pool)
            .await?,
        0
    );
    sqlx::query("INSERT INTO tracks(title,artist,album,duration_sec,stage,existing_library_key,existing_file_path)
        SELECT lpad(n::text,4,'0'),'Artist','Album',12,'ready','mint-fs:'||n||'.mp3','/synthetic/music/'||n||'.mp3' FROM generate_series(1,125) n")
        .execute(pool).await?;
    sqlx::query("INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path,file_path) VALUES
        ('bad source','Artist','ready',NULL,NULL,'/synthetic/music/acquired.mp3'),
        ('bad path','Artist','ready','mint-fs:../bad.mp3','/synthetic/music/../bad.mp3',NULL),
        ('bad extension','Artist','ready','mint-fs:bad.txt','/synthetic/music/bad.txt',NULL),
        ('bad override','Artist','ready','mint-fs:override.mp3','/synthetic/music/override.mp3','/other/file.mp3')")
        .execute(pool).await?;
    let selected: Uuid = sqlx::query_scalar("SELECT id FROM tracks WHERE title='0105'")
        .fetch_one(pool)
        .await?;
    exercise_caller_transaction(pool, a, selected).await?;
    let page = open_queue(pool, a, root, None, input(false, Some(selected))).await?;
    assert_eq!(
        (
            page.context.total,
            page.context.revision,
            page.context.position,
            page.context.offset
        ),
        (125, 1, 104, 84)
    );
    assert_eq!(page.items.len(), 41);
    assert_eq!(page.items[20].id, selected);
    assert_eq!(page.items[20].duration, 12000);
    let id = page.context.id;
    assert_eq!(
        queue_page(pool, b, root, None, id, 0)
            .await
            .unwrap_err()
            .status,
        404
    );
    let first = queue_page(pool, a, root, None, id, -8).await?;
    assert_eq!(
        (
            first.context.position,
            first.context.offset,
            first.items.len()
        ),
        (0, 0, 100)
    );
    let tail = queue_page(pool, a, root, None, id, i64::MAX).await?;
    assert_eq!(
        (tail.context.position, tail.context.offset, tail.items.len()),
        (124, 104, 21)
    );
    let shuffled = open_queue(pool, a, root, None, input(true, Some(selected))).await?;
    assert!(shuffled.context.shuffle);
    assert_eq!(
        shuffled.items[20.min(shuffled.context.position as usize)].id,
        selected
    );
    let permutation: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT track_id) FROM playback_queue_entries WHERE queue_id=$1",
    )
    .bind(shuffled.context.id)
    .fetch_one(pool)
    .await?;
    assert_eq!(permutation, 125);
    for collection in [
        serde_json::json!({"kind":"spotify","id":"00000000-0000-4000-8000-000000000001"}),
        serde_json::json!({"kind":"library","filters":null}),
    ] {
        let v: QueueOpen =
            serde_json::from_value(serde_json::json!({"collection":collection,"shuffle":false}))?;
        assert_eq!(
            open_queue(pool, a, root, None, v).await.unwrap_err().status,
            400
        );
    }
    let missing: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM playback_queues WHERE user_id=$1")
        .bind(a)
        .fetch_one(pool)
        .await?;
    assert_eq!(
        open_queue(pool, a, root, None, input(false, Some(missing)))
            .await
            .unwrap_err()
            .status,
        409
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues WHERE user_id=$1")
            .bind(a)
            .fetch_one(pool)
            .await?,
        before
    );
    sqlx::query("UPDATE playback_queues SET expires_at=now()-interval '1 second' WHERE id=$1")
        .bind(id)
        .execute(pool)
        .await?;
    assert_eq!(
        queue_page(pool, a, root, None, id, 0)
            .await
            .unwrap_err()
            .status,
        404
    );
    let occurrence: Uuid = sqlx::query_scalar("UPDATE playback_queue_entries SET source_occurrence_id=gen_random_uuid() WHERE queue_id=$1 AND position=0 RETURNING source_occurrence_id").bind(shuffled.context.id).fetch_one(pool).await?;
    assert_eq!(
        queue_page(pool, a, root, None, shuffled.context.id, 0)
            .await?
            .items[0]
            .occurrence_id,
        Some(occurrence)
    );
    sqlx::query("UPDATE tracks SET existing_file_path='/outside.mp3' WHERE id=(SELECT track_id FROM playback_queue_entries WHERE queue_id=$1 AND position=0)").bind(shuffled.context.id).execute(pool).await?;
    assert_eq!(
        queue_page(pool, a, root, None, shuffled.context.id, 0)
            .await
            .unwrap_err()
            .status,
        409
    );
    sqlx::query("UPDATE tracks SET existing_file_path='/synthetic/music/' || substring(existing_library_key from 9) WHERE id=(SELECT track_id FROM playback_queue_entries WHERE queue_id=$1 AND position=0)").bind(shuffled.context.id).execute(pool).await?;
    assert_eq!(
        queue_page(pool, a, root, None, shuffled.context.id, 0)
            .await?
            .items
            .len(),
        100
    );
    sqlx::query("DELETE FROM playback_queue_entries WHERE queue_id=$1 AND position=1")
        .bind(shuffled.context.id)
        .execute(pool)
        .await?;
    assert_eq!(
        queue_page(pool, a, root, None, shuffled.context.id, 0)
            .await
            .unwrap_err()
            .status,
        409
    );
    let other = open_queue(pool, b, root, None, input(false, None)).await?;
    let (c, d) = tokio::join!(
        open_queue(pool, a, root, None, input(false, None)),
        open_queue(pool, a, root, None, input(false, None))
    );
    assert_ne!(c?.context.id, d?.context.id);
    let before_edit = queue_page(pool, b, root, None, other.context.id, 0).await?;
    assert_eq!(before_edit.context.total, 125);
    let mut edit = pool.begin().await?;
    sqlx::query("UPDATE playback_queues SET revision=revision+1 WHERE id=$1")
        .bind(other.context.id)
        .execute(&mut *edit)
        .await?;
    sqlx::query("UPDATE playback_queue_entries SET position=124-position WHERE queue_id=$1")
        .bind(other.context.id)
        .execute(&mut *edit)
        .await?;
    let during = queue_page(pool, b, root, None, other.context.id, 0).await?;
    assert_eq!(during.context.revision, 1);
    assert_eq!(during.items[0].id, before_edit.items[0].id);
    edit.commit().await?;
    let after = queue_page(pool, b, root, None, other.context.id, 0).await?;
    assert_eq!(after.context.revision, 2);
    assert_ne!(after.items[0].id, before_edit.items[0].id);
    sqlx::query("UPDATE playback_queues SET expires_at=now()-interval '1 second' WHERE id=$1")
        .bind(shuffled.context.id)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO tracks(title,artist,stage,existing_library_key,existing_file_path)
        SELECT 'overflow'||n,'Bulk','ready','mint-fs:bulk/'||n||'.flac','/synthetic/music/bulk/'||n||'.flac' FROM generate_series(1,50000) n").execute(pool).await?;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM playback_queues WHERE user_id=$1")
        .bind(a)
        .fetch_one(pool)
        .await?;
    assert_eq!(
        open_queue(pool, a, root, None, input(false, None))
            .await
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM playback_queues WHERE user_id=$1")
            .bind(a)
            .fetch_one(pool)
            .await?,
        before
    );
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM playback_queues WHERE id=$1)")
            .bind(shuffled.context.id)
            .fetch_one(pool)
            .await?
    );
    assert_eq!(
        queue_page(pool, b, root, None, other.context.id, 0)
            .await?
            .context
            .total,
        125
    );
    Ok(())
}

fn collection_input(
    collection: serde_json::Value,
    shuffle: bool,
    track: Option<Uuid>,
    occurrence: Option<Uuid>,
) -> QueueOpen {
    serde_json::from_value(serde_json::json!({
        "collection": collection, "shuffle": shuffle, "trackId": track, "occurrenceId": occurrence
    }))
    .unwrap()
}

async fn exercise_collections(pool: &PgPool) -> Result<()> {
    let root = Path::new("/synthetic/music");
    let users: Vec<Uuid> = sqlx::query_scalar("INSERT INTO users(email,name,password_hash) VALUES ('collections-a@example.invalid','A','x'),('collections-b@example.invalid','B','x'),('collections-c@example.invalid','C','x') RETURNING id").fetch_all(pool).await?;
    let (a, b, c) = (users[0], users[1], users[2]);
    let tracks: Vec<Uuid> = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage,existing_library_key,existing_file_path) VALUES
      ('A','Å Queue','One','ready','mint-fs:queue-a.flac','/synthetic/music/queue-a.flac'),
      ('B','Å Queue','One','ready','mint-fs:queue-b.mp3','/synthetic/music/queue-b.mp3'),
      ('C','Å Queue',NULL,'ready','mint-fs:queue-c.wav','/synthetic/music/queue-c.wav'),
      ('Bad','Å Queue','One','ready','mint-fs:../queue-bad.mp3','/synthetic/music/../queue-bad.mp3')
      RETURNING id").fetch_all(pool).await?;
    let (t1, t2, t3, bad) = (tracks[0], tracks[1], tracks[2], tracks[3]);
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES ($1,$3),($1,$4),($1,$5),($2,$6)")
        .bind(a)
        .bind(b)
        .bind(t1)
        .bind(t2)
        .bind(bad)
        .bind(t3)
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES ($1,$3,'youtube'),($1,$4,'other'),($2,$5,'youtube')")
        .bind(a).bind(b).bind(t1).bind(t2).bind(t3).execute(pool).await?;
    let liked = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(serde_json::json!({"kind":"liked"}), false, None, None),
    )
    .await?;
    assert_eq!(
        liked.items.iter().map(|x| x.id).collect::<Vec<_>>(),
        vec![t1]
    );
    let native = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(
            serde_json::json!({"kind":"native-liked"}),
            false,
            None,
            None,
        ),
    )
    .await?;
    assert_eq!(
        native.items.iter().map(|x| x.id).collect::<Vec<_>>(),
        vec![t1, t2]
    );
    // Plays in the order the listener sees.
    sqlx::query(
        "UPDATE music_likes SET created_at=now()-interval '1 day' WHERE track_id=$1 AND user_id=$2",
    )
    .bind(t1)
    .bind(a)
    .execute(pool)
    .await?;
    for (sort, expected) in [("recent", vec![t2, t1]), ("title", vec![t1, t2])] {
        let sorted = open_queue(
            pool,
            a,
            root,
            None,
            collection_input(
                serde_json::json!({"kind":"native-liked","id":"","sort":sort}),
                false,
                None,
                None,
            ),
        )
        .await?;
        assert_eq!(
            sorted.items.iter().map(|x| x.id).collect::<Vec<_>>(),
            expected,
            "{sort}"
        );
    }
    let one = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(
            serde_json::json!({"kind":"native-liked","id":t2}),
            false,
            None,
            None,
        ),
    )
    .await?;
    assert_eq!(one.items.iter().map(|x| x.id).collect::<Vec<_>>(), vec![t2]);
    assert_eq!(
        open_queue(
            pool,
            b,
            root,
            None,
            collection_input(
                serde_json::json!({"kind":"native-liked","id":t1}),
                false,
                None,
                None
            )
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    let artist_id = format!("ar_{}", URL_SAFE_NO_PAD.encode("Å Queue".as_bytes()));
    let album_id = format!(
        "al_{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&["Å Queue", "One"])?)
    );
    let artist = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(
            serde_json::json!({"kind":"artist","id":artist_id}),
            false,
            None,
            None,
        ),
    )
    .await?;
    assert_eq!(
        artist.items.iter().map(|x| x.id).collect::<Vec<_>>(),
        vec![t1, t2, t3]
    );
    let album = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(
            serde_json::json!({"kind":"album","id":album_id}),
            false,
            None,
            None,
        ),
    )
    .await?;
    assert_eq!(
        album.items.iter().map(|x| x.id).collect::<Vec<_>>(),
        vec![t1, t2]
    );
    let empty_album_id = format!(
        "al_{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&["Å Queue", ""])?)
    );
    let empty_album = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(
            serde_json::json!({"kind":"album","id":empty_album_id}),
            false,
            None,
            None,
        ),
    )
    .await?;
    assert_eq!(
        empty_album.items.iter().map(|x| x.id).collect::<Vec<_>>(),
        vec![t3]
    );
    for collection in [
        serde_json::json!({"kind":"artist","id":"ar_YQ=="}),
        serde_json::json!({"kind":"album","id":"al_WyJhIiwgImIiXQ"}),
        serde_json::json!({"kind":"playlist","id":"bad"}),
    ] {
        assert_eq!(
            open_queue(
                pool,
                a,
                root,
                None,
                collection_input(collection, false, None, None)
            )
            .await
            .unwrap_err()
            .status,
            400
        );
    }
    let imported: Uuid = sqlx::query_scalar(
        "INSERT INTO playlists(user_id,title) VALUES($1,'Imported') RETURNING id",
    )
    .bind(a)
    .fetch_one(pool)
    .await?;
    sqlx::query("INSERT INTO playlist_tracks(playlist_id,track_id,position) VALUES ($1,$2,7),($1,$3,2),($1,$4,3)")
        .bind(imported).bind(t1).bind(t2).bind(bad).execute(pool).await?;
    let imported_collection = serde_json::json!({"kind":"playlist","id":imported});
    let page = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(imported_collection.clone(), false, None, None),
    )
    .await?;
    assert_eq!(
        page.items
            .iter()
            .map(|x| (x.id, x.occurrence_id))
            .collect::<Vec<_>>(),
        vec![(t2, None), (t1, None)]
    );
    assert_eq!(
        open_queue(
            pool,
            b,
            root,
            None,
            collection_input(imported_collection, false, None, None)
        )
        .await
        .unwrap_err()
        .status,
        404
    );
    let fixed: Uuid = sqlx::query_scalar(
        "INSERT INTO music_collections(owner_id,title) VALUES($1,'Fixed') RETURNING id",
    )
    .bind(a)
    .fetch_one(pool)
    .await?;
    let entries: Vec<Uuid> = sqlx::query_scalar("INSERT INTO music_entries(collection_id,track_id,position) VALUES ($1,$2,0),($1,$3,1),($1,$2,2),($1,$4,3) RETURNING id")
        .bind(fixed).bind(t1).bind(t2).bind(bad).fetch_all(pool).await?;
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,false),($1,$3,true)").bind(fixed).bind(b).bind(c).execute(pool).await?;
    let fixed_collection = serde_json::json!({"kind":"playlist","id":fixed});
    assert_eq!(
        open_queue(
            pool,
            b,
            root,
            None,
            collection_input(fixed_collection.clone(), false, None, None)
        )
        .await
        .unwrap_err()
        .status,
        404
    );
    let fixed_page = open_queue(
        pool,
        c,
        root,
        None,
        collection_input(fixed_collection.clone(), false, Some(t1), Some(entries[2])),
    )
    .await?;
    assert_eq!(fixed_page.context.position, 2);
    assert_eq!(
        fixed_page
            .items
            .iter()
            .map(|x| (x.id, x.occurrence_id))
            .collect::<Vec<_>>(),
        vec![
            (t1, Some(entries[0])),
            (t2, Some(entries[1])),
            (t1, Some(entries[2]))
        ]
    );
    assert_eq!(
        open_queue(
            pool,
            a,
            root,
            None,
            collection_input(fixed_collection.clone(), false, Some(t1), Some(entries[1]))
        )
        .await
        .unwrap_err()
        .status,
        409
    );
    let shuffled = open_queue(
        pool,
        a,
        root,
        None,
        collection_input(fixed_collection, true, Some(t1), Some(entries[2])),
    )
    .await?;
    assert_eq!(
        shuffled.items[shuffled.context.position as usize].occurrence_id,
        Some(entries[2])
    );
    let mut ids = shuffled
        .items
        .iter()
        .map(|x| x.occurrence_id.unwrap())
        .collect::<Vec<_>>();
    ids.sort_unstable();
    let mut expected = entries[..3].to_vec();
    expected.sort_unstable();
    assert_eq!(ids, expected);
    let smart: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,rules) VALUES($1,'Smart','{}'::jsonb) RETURNING id").bind(a).fetch_one(pool).await?;
    assert_eq!(
        open_queue(
            pool,
            a,
            root,
            None,
            collection_input(
                serde_json::json!({"kind":"playlist","id":smart}),
                false,
                None,
                None
            )
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    let large: Uuid = sqlx::query_scalar(
        "INSERT INTO music_collections(owner_id,title) VALUES($1,'Large') RETURNING id",
    )
    .bind(c)
    .fetch_one(pool)
    .await?;
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) SELECT $1,$2,n FROM generate_series(1,50000) n")
        .bind(large).bind(t1).execute(pool).await?;
    let large_collection = serde_json::json!({"kind":"playlist","id":large});
    let large_page = open_queue(
        pool,
        c,
        root,
        None,
        collection_input(large_collection.clone(), false, None, None),
    )
    .await?;
    assert_eq!(large_page.context.total, 50_000);
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,50001)")
        .bind(large)
        .bind(t1)
        .execute(pool)
        .await?;
    assert_eq!(
        open_queue(
            pool,
            c,
            root,
            None,
            collection_input(large_collection, false, None, None)
        )
        .await
        .unwrap_err()
        .status,
        400
    );
    assert_eq!(
        queue_page(pool, c, root, None, large_page.context.id, 0)
            .await?
            .context
            .total,
        50_000
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires API_QUEUE_TEST_DATABASE_URL and CREATE DATABASE privileges"]
async fn real_queue_contract() -> Result<()> {
    let input = std::env::var("API_QUEUE_TEST_DATABASE_URL")
        .context("API_QUEUE_TEST_DATABASE_URL is required")?;
    let mut url = test_url(&input)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to queue test database"))?;
    let nonce: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(&admin)
        .await?;
    let db = format!("mint_queue_{}", nonce.simple());
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    url.set_path(&db);
    let result = std::panic::AssertUnwindSafe(async {
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to isolated queue test database"))?;
        let result = async {
            migrate(&pool).await?;
            exercise(&pool).await?;
            upload_privacy(&pool).await?;
            exercise_collections(&pool).await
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
    cleanup.context("failed to drop isolated queue test database")?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
