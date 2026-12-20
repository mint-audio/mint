use super::*;
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::Instant,
};

const MAX_ROWS: usize = 5_000;
const MAX_TEXT: usize = 8 * 1024 * 1024;

fn invalid_data() -> sqlx::Error {
    sqlx::Error::Protocol("Playlist data exceeds supported limits or is invalid.".into())
}

fn add_text(total: &mut usize, text: Option<&str>) -> Result<(), sqlx::Error> {
    *total = total.saturating_add(text.map_or(0, str::len));
    if *total > MAX_TEXT {
        return Err(invalid_data());
    }
    Ok(())
}

/// Returns complete accessible rows, or an error rather than truncating legacy data.
pub(super) async fn list(state: &State, user: Uuid) -> Result<Value, ()> {
    let mut result = timeout(IO_TIMEOUT, async {
        let mut tx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout = '4s'")
            .execute(&mut *tx).await?;
        let mut total = 0;
        let mut collections = Vec::new();
        {
            let mut rows = sqlx::query(
                "SELECT c.id,c.owner_id,
                    CASE WHEN octet_length(c.title)<=16384 THEN c.title END AS title,
                    CASE WHEN octet_length(c.description)<=16384 THEN c.description END AS description,
                    CASE WHEN octet_length(c.artwork_url)<=16384 THEN c.artwork_url END AS artwork_url,
                    CASE WHEN octet_length(c.rules::text)<=16384 THEN c.rules::text END AS rules,
                    (octet_length(c.title)>16384 OR octet_length(c.description)>16384
                     OR coalesce(octet_length(c.artwork_url)>16384,false)
                     OR coalesce(octet_length(c.rules::text)>16384,false)) AS oversized,
                    c.revision,c.on_profile,c.created_at,c.updated_at,coalesce(o.pinned,false) AS pinned,o.folder_id,m.can_edit
                 FROM music_collections c LEFT JOIN music_organization o
                   ON o.collection_id=c.id AND o.user_id=$1
                 LEFT JOIN music_members m ON m.collection_id=c.id AND m.user_id=$1 AND m.accepted
                 WHERE c.owner_id=$1 OR m.user_id IS NOT NULL
                 ORDER BY coalesce(o.pinned,false) DESC,c.title,c.id LIMIT 5001"
            ).bind(user).fetch(&mut *tx);
            while let Some(row) = rows.try_next().await? {
                if collections.len() == MAX_ROWS || row.try_get::<bool, _>("oversized")? {
                    return Err(invalid_data());
                }
                for key in ["title", "description", "artwork_url", "rules"] {
                    add_text(&mut total, row.try_get::<Option<&str>, _>(key)?)?;
                }
                let rules = row.try_get::<Option<String>, _>("rules")?
                    .map(|value| serde_json::from_str::<Value>(&value).map_err(|_| invalid_data()))
                    .transpose()?.unwrap_or(Value::Null);
                let owner: Uuid = row.try_get("owner_id")?;
                let created: DateTime<Utc> = row.try_get("created_at")?;
                let updated: DateTime<Utc> = row.try_get("updated_at")?;
                collections.push(json!({
                    "id":row.try_get::<Uuid,_>("id")?, "ownerId":owner,
                    "title":row.try_get::<String,_>("title")?,
                    "description":row.try_get::<String,_>("description")?,
                    "artworkUrl":row.try_get::<Option<String>,_>("artwork_url")?, "rules":rules,
                    "revision":row.try_get::<i32,_>("revision")?,
                    "createdAt":created.to_rfc3339_opts(chrono::SecondsFormat::Millis,true),
                    "updatedAt":updated.to_rfc3339_opts(chrono::SecondsFormat::Millis,true),
                    "role":if owner == user { "owner" } else { collection_store::member_role(row.try_get::<Option<bool>,_>("can_edit")?.unwrap_or(false)) },
                    "onProfile":row.try_get::<bool,_>("on_profile")?,
                    "pinned":row.try_get::<bool,_>("pinned")?,
                    "folderId":row.try_get::<Option<Uuid>,_>("folder_id")?
                }));
            }
        }
        let mut folders = Vec::new();
        {
            let mut rows = sqlx::query(
                "SELECT id,user_id,CASE WHEN octet_length(title)<=16384 THEN title END AS title,
                    octet_length(title)>16384 AS oversized
                 FROM music_folders WHERE user_id=$1 ORDER BY title,id LIMIT 5001"
            ).bind(user).fetch(&mut *tx);
            while let Some(row) = rows.try_next().await? {
                if folders.len() == MAX_ROWS || row.try_get::<bool, _>("oversized")? {
                    return Err(invalid_data());
                }
                let title: String = row.try_get("title")?;
                add_text(&mut total, Some(&title))?;
                folders.push(json!({"id":row.try_get::<Uuid,_>("id")?,
                    "userId":row.try_get::<Uuid,_>("user_id")?, "title":title}));
            }
        }
        let mut invitations = Vec::new();
        {
            let mut rows = sqlx::query(
                "SELECT c.id,CASE WHEN octet_length(c.title)<=16384 THEN c.title END AS title,
                    CASE WHEN octet_length(u.name)<=16384 THEN u.name END AS owner,
                    (octet_length(c.title)>16384 OR octet_length(u.name)>16384) AS oversized
                 FROM music_members m JOIN music_collections c ON c.id=m.collection_id
                   JOIN users u ON u.id=c.owner_id
                 WHERE m.user_id=$1 AND m.accepted=false ORDER BY c.title,c.id LIMIT 5001"
            ).bind(user).fetch(&mut *tx);
            while let Some(row) = rows.try_next().await? {
                if invitations.len() == MAX_ROWS || row.try_get::<bool, _>("oversized")? {
                    return Err(invalid_data());
                }
                let title: String = row.try_get("title")?;
                let owner: String = row.try_get("owner")?;
                add_text(&mut total, Some(&title))?;
                add_text(&mut total, Some(&owner))?;
                invitations.push(json!({"id":row.try_get::<Uuid,_>("id")?, "title":title, "owner":owner}));
            }
        }
        let pins = library_pins::list(&mut tx, user).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(json!({"collections":collections,"folders":folders,"invitations":invitations,"pins":pins}))
    }).await.map_err(|_| ())?.map_err(|_| ())?;
    if let Some(collections) = result["collections"].as_array_mut() {
        add_covers(state, user, collections).await;
    }
    Ok(result)
}

/// Songs read from the top of a playlist when looking for four different albums.
const COVER_SCAN: i64 = 40;
const COVER_TILES: usize = 4;
const COVER_TIMEOUT: Duration = Duration::from_secs(2);
const SMART_COVER_TTL: Duration = Duration::from_secs(300);
const MAX_SMART_COVERS: usize = 4_000;

type SmartCover = (Instant, Vec<String>);
/// Smart playlists have no stored songs, so their covers are kept briefly instead of rerunning every rule per listing.
static SMART_COVERS: Mutex<BTreeMap<(Uuid, Uuid, i64), SmartCover>> = Mutex::new(BTreeMap::new());

/// Songs of one album share a cover; a song without an album stands for itself.
const COVER_KEY: &str = "coalesce(nullif(lower(trim(t.album)),''),t.id::text)";

/// Artwork of the first different albums in each fixed playlist.
pub(super) async fn fixed_covers(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<String>>, sqlx::Error> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(&format!(
        "SELECT c.id,p.track_id FROM unnest($2::uuid[]) AS c(id) CROSS JOIN LATERAL (
           SELECT DISTINCT ON (f.cover) f.* FROM (
             SELECT e.track_id,e.position,e.id AS entry,{} AS cover
             FROM music_entries e JOIN tracks t ON t.id=e.track_id
             WHERE e.collection_id=c.id AND {} AND {}
             ORDER BY e.position,e.id LIMIT {COVER_SCAN}) f
           ORDER BY f.cover,f.position,f.entry) p
         ORDER BY c.id,p.position,p.entry",
        COVER_KEY,
        catalog::BROWSER_HAS_ART,
        local_track::upload_access("$1")
    ))
    .bind(user)
    .bind(ids)
    .fetch_all(&mut **tx)
    .await?;
    let mut covers: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (id, track) in rows {
        let urls = covers.entry(id).or_default();
        if urls.len() < COVER_TILES {
            urls.push(format!("/api/artwork/{track}"));
        }
    }
    Ok(covers)
}

async fn smart_cover(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    rules: &Value,
) -> Result<Vec<String>, sqlx::Error> {
    let Ok(selection) = playback_queue::smart_selection(rules.clone()) else {
        return Ok(Vec::new());
    };
    let source = selection
        .source()
        .replace("$5", "$1")
        .replace("$6", "$2")
        .replace("$7", "$3")
        .replace("$8", "$4");
    let tracks: Vec<Uuid> = sqlx::query_scalar(&format!(
        "SELECT p.id FROM (SELECT DISTINCT ON (f.cover) f.* FROM (
           SELECT t.id,t.smart_position,{} AS cover FROM {source}
           WHERE {} ORDER BY t.smart_position LIMIT {COVER_SCAN}) f
           ORDER BY f.cover,f.smart_position) p
         ORDER BY p.smart_position LIMIT {COVER_TILES}",
        COVER_KEY,
        catalog::BROWSER_HAS_ART
    ))
    .bind(user)
    .bind(id)
    .bind(&selection.filters)
    .bind(rules)
    .fetch_all(&mut **tx)
    .await?;
    Ok(tracks.iter().map(|track| format!("/api/artwork/{track}")).collect())
}

async fn load_covers(
    state: &State,
    user: Uuid,
    playlists: &mut [Value],
) -> Result<(), sqlx::Error> {
    let id = |playlist: &Value| playlist["id"].as_str().and_then(|id| Uuid::parse_str(id).ok());
    let automatic = |playlist: &Value| playlist["artworkUrl"].is_null();
    let fixed: Vec<Uuid> = playlists
        .iter()
        .filter(|p| automatic(p) && p["rules"].is_null())
        .filter_map(id)
        .collect();
    let mut tx = state.db.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '1500ms'").execute(&mut *tx).await?;
    if !fixed.is_empty() {
        let mut covers = fixed_covers(&mut tx, user, &fixed).await?;
        for playlist in playlists.iter_mut() {
            if let Some(urls) = id(playlist).and_then(|id| covers.remove(&id)) {
                playlist["artworkUrls"] = json!(urls);
            }
        }
    }
    for playlist in playlists.iter_mut().filter(|p| automatic(p) && !p["rules"].is_null()) {
        let Some(playlist_id) = id(playlist) else { continue };
        let key = (user, playlist_id, playlist["revision"].as_i64().unwrap_or(0));
        let known = SMART_COVERS.lock().ok().and_then(|covers| {
            covers.get(&key).filter(|(at, _)| at.elapsed() < SMART_COVER_TTL).map(|(_, urls)| urls.clone())
        });
        let (urls, failure) = match known {
            Some(urls) => (urls, None),
            None => {
                let found = smart_cover(&mut tx, user, playlist_id, &playlist["rules"]).await;
                let (urls, failure) = match found {
                    Ok(urls) => (urls, None),
                    // Remembered too, so one slow rule cannot cost every listing its time limit.
                    Err(failure) => (Vec::new(), Some(failure)),
                };
                if let Ok(mut covers) = SMART_COVERS.lock() {
                    if covers.len() >= MAX_SMART_COVERS {
                        covers.clear();
                    }
                    covers.insert(key, (Instant::now(), urls.clone()));
                }
                (urls, failure)
            }
        };
        playlist["artworkUrls"] = json!(urls);
        if let Some(failure) = failure {
            return Err(failure);
        }
    }
    tx.commit().await
}

/// Adds `artworkUrls`, the automatic cover, to playlists without one of their own. Covers are
/// decoration: if they cannot be read in time the playlists are still returned.
pub(super) async fn add_covers(state: &State, user: Uuid, playlists: &mut [Value]) {
    for playlist in playlists.iter_mut() {
        playlist["artworkUrls"] = json!([]);
    }
    let _ = timeout(COVER_TIMEOUT, load_covers(state, user, playlists)).await;
}
