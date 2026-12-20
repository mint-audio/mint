//! What members and administrators set for a feature. Each value is checked against its field; secrets go into the
//! database encrypted and never back to an app.
use super::*;
use billing::{admin_body, admin_only, member_body};
use mint_sources::feature::{Field, Kind};
use serde_json::Map;

const LIMIT: usize = 64 << 10;

pub(super) fn object(value: Value) -> Map<String, Value> { match value { Value::Object(map) => map, _ => Map::new() } }

/// Every setting that isn't secret: what somebody chose, where it still fits, or else what the plugin begins with.
pub(super) fn complete(fields: &[Field], stored: &Map<String, Value>) -> Map<String, Value> {
    let value = |field: &Field| stored.get(&field.id).and_then(|value| field.check(value).ok()).unwrap_or_else(|| field.value.clone());
    fields.iter().filter(|field| !field.is_secret()).map(|field| (field.id.clone(), value(field))).collect()
}

fn put(settings: &mut Map<String, Value>, field: &Field, value: Value) {
    if value.is_null() { settings.remove(&field.id); } else { settings.insert(field.id.clone(), value); }
}

struct Stored { settings: Map<String, Value>, secrets: Map<String, Value>, ticks: Value }

async fn stored(db: &PgPool, kit: &Kit) -> Result<Stored, sqlx::Error> {
    let row: Option<(Value, Value, Value)> = sqlx::query_as("SELECT settings,secrets,ticks FROM plugin_features WHERE plugin_id=$1").bind(kit.plugin.id).fetch_optional(db).await?;
    let (settings, secrets, ticks) = row.unwrap_or_default();
    Ok(Stored { settings: object(settings), secrets: object(secrets), ticks })
}

/// The server's settings as the plugin gets them with every question, secrets in plain text or `null`.
pub(super) async fn for_plugin(db: &PgPool, kit: &Kit) -> Result<Value, sqlx::Error> {
    if kit.feature.server.is_empty() { return Ok(json!({})); }
    let stored = stored(db, kit).await?;
    let mut all = complete(&kit.feature.server, &stored.settings);
    for field in kit.feature.server.iter().filter(|field| field.is_secret()) {
        let open = |sealed: &Value| secrets::decrypt_secret(&secrets::encryption_key().ok()?, sealed.as_str()?).ok();
        all.insert(field.id.clone(), json!(stored.secrets.get(&field.id).and_then(open)));
    }
    Ok(Value::Object(all))
}

/// The settings without any secret.
pub(super) async fn server_values(db: &PgPool, kit: &Kit) -> Result<Map<String, Value>, sqlx::Error> { Ok(complete(&kit.feature.server, &stored(db, kit).await?.settings)) }

/// Puts the given values over the ones there are. `null` is for one that was cleared: it goes, and what the plugin begins
/// with counts again. The error is for the person who typed them.
fn fill_in(fields: &[Field], given: &Value, mut put: impl FnMut(&Field, Value)) -> Result<(), Response> {
    if given.is_null() { return Ok(()); }
    let Some(given) = given.as_object() else { return Err(fail(StatusCode::BAD_REQUEST, "Send the settings as an object.")) };
    for (id, value) in given {
        let field = fields.iter().find(|field| field.id == *id).ok_or_else(|| ask::wrong("That setting isn’t here any more. Load the page again.", Some(id)))?;
        let empty = value.as_str().is_some_and(|text| text.trim().is_empty()) && !matches!(field.kind, Kind::Text { .. });
        let value = if value.is_null() || empty {
            if field.needed { return Err(ask::wrong("This is needed.", Some(id))); }
            Value::Null
        } else {
            field.check(value).map_err(|error| ask::wrong(&error, Some(id)))?
        };
        put(field, value);
    }
    Ok(())
}

// ----- members --------------------------------------------------------------------------------------------------

/// Also for a feature that this member has turned off, so that they can turn it on again.
async fn mine(state: &State, user: Uuid, id: &str, acts: bool) -> Result<Asker, Response> {
    let kit = find(state, id).await.map_err(oops)?.filter(Kit::works).ok_or_else(gone)?;
    if !within_limit(kit.plugin.id, user, if acts { ACTS } else { READS }) { return Err(too_much()); }
    Asker::new(&state.db, kit, user).await.map_err(oops)
}

fn view(asker: &Asker) -> Value {
    let feature = &asker.kit.feature;
    let knows: Vec<String> = feature.asks().into_iter().filter(|ask| ask.starts_with("hears:") || ask.starts_with("knows:")).collect();
    let values = complete(&feature.member, &asker.settings);
    json!({"on": asker.on, "notices": asker.notices, "knows": sentences(&knows), "fields": feature.member.iter().map(|field| field.show(&values[&field.id])).collect::<Vec<_>>()})
}

pub(super) async fn show(AxumState(state): AxumState<State>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let work = async {
        let session = member(&state, &headers, false).await?;
        Ok(reply(StatusCode::OK, view(&mine(&state, session.user_id, &id, false).await?)))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

pub(super) async fn change(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let work = async {
        let (session, body) = member_body(&state, request, LIMIT).await?;
        let mut asker = mine(&state, session.user_id, &id, true).await?;
        let fields = asker.kit.feature.clone();
        let mut settings = asker.settings.clone();
        fill_in(&fields.member, &body["values"], |field, value| put(&mut settings, field, value))?;
        let was_on = asker.on;
        asker.on = body["on"].as_bool().unwrap_or(was_on);
        asker.notices = body["notices"].as_bool().unwrap_or(asker.notices);
        // That somebody turns it off is the last the plugin hears of them until they turn it on again.
        let changed = asker.on != was_on || complete(&fields.member, &settings) != complete(&fields.member, &asker.settings);
        let save = async {
            let mut tx = state.db.begin().await?;
            sqlx::query("UPDATE plugin_members SET enabled=$3,notices=$4,settings=$5 WHERE plugin_id=$1 AND user_id=$2")
                .bind(asker.kit.plugin.id).bind(asker.user).bind(asker.on).bind(asker.notices).bind(json!(settings)).execute(&mut *tx).await?;
            if changed { heard::settings(&mut tx, asker.user, asker.kit.plugin.id).await?; }
            tx.commit().await
        };
        save.await.map_err(oops)?;
        asker.settings = settings;
        Ok(reply(StatusCode::OK, view(&asker)))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

/// The plugin forgets this member, and Mint forgets how it knew them. Whether it is on stays as it was.
pub(super) async fn erase(AxumState(state): AxumState<State>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let work = async {
        let session = member(&state, &headers, true).await?;
        let asker = mine(&state, session.user_id, &id, true).await?;
        let (plugin, user) = (asker.kit.plugin.id, asker.user);
        let forget = async {
            let mut tx = state.db.begin().await?;
            heard::left(&mut tx, user, Some(plugin), "erased").await?;
            sqlx::query("DELETE FROM plugin_notices WHERE plugin_id=$1 AND user_id=$2").bind(plugin).bind(user).execute(&mut *tx).await?;
            sqlx::query(&format!("UPDATE plugin_members SET alias={},settings='{{}}' WHERE plugin_id=$1 AND user_id=$2", heard::ALIAS)).bind(plugin).bind(user).execute(&mut *tx).await?;
            tx.commit().await
        };
        forget.await.map_err(oops)?;
        let asker = Asker::new(&state.db, asker.kit, user).await.map_err(oops)?;
        Ok(reply(StatusCode::OK, view(&asker)))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

// ----- administrators -------------------------------------------------------------------------------------------

/// One that is switched off, or that this Mint can't use, still says why.
pub(super) async fn kit_for_admins(state: &State, id: &str) -> Result<Kit, Response> { find(state, id).await.map_err(oops)?.ok_or_else(gone) }

pub(super) async fn server_view(state: &State, kit: &Kit) -> Result<Value, Response> {
    let (db, feature, id) = (&state.db, &kit.feature, kit.plugin.id);
    let stored = stored(db, kit).await.map_err(oops)?;
    let mut values = complete(&feature.server, &stored.settings);
    values.extend(feature.server.iter().filter(|field| field.is_secret()).map(|field| (field.id.clone(), if stored.secrets.contains_key(&field.id) { json!(true) } else { Value::Null })));
    let (waiting, trouble, trouble_at): (i64, Option<String>, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT (SELECT count(*) FROM plugin_events WHERE plugin_id=p.id),trouble,trouble_at FROM plugins p WHERE id=$1").bind(id).fetch_one(db).await.map_err(oops)?;
    let about = timeout(PATIENCE, kit.program.about()).await.ok().and_then(Result::ok);
    let services: Vec<Value> = feature.services.iter().map(|service| {
        let now = about.as_ref().and_then(|about| about.services.iter().find(|now| now.id == service.id));
        let state = now.map_or("stopped", |now| now.state.as_str());
        let word = match state { "running" => "Running", "starting" => "Starting", _ => "Not running" };
        let note = now.map(|now| now.note.trim()).filter(|note| !note.is_empty());
        let since = now.and_then(|now| DateTime::from_timestamp_millis(i64::try_from(now.since?).ok()?));
        json!({"id": service.id, "name": service.name, "about": service.about, "state": state, "ok": matches!(state, "running" | "starting"), "since": since,
            "note": note, "text": note.map_or_else(|| word.to_owned(), |note| format!("{word}. {note}"))})
    }).collect();
    let pages: Vec<Value> = feature.pages.iter().filter(|page| page.admin).map(|page| json!({"id": page.id, "name": page.name, "icon": page.icon})).collect();
    // Where a service sends people back to has to be typed in there, and only Mint knows it.
    let back = spotify_import::callback_url(state, &kit.program.id);
    let show = |field: &Field| {
        let mut shown = field.show(&values[&field.id]);
        if let Some(help) = field.help.as_ref().filter(|help| help.contains("{callback}")) { shown["help"] = json!(help.replace("{callback}", &back)); }
        shown
    };
    Ok(json!({"on": kit.enabled, "fields": feature.server.iter().map(show).collect::<Vec<_>>(), "asks": sentences(&asks(kit)),
        "services": services, "schedule": ticks::view(feature, &stored.ticks), "waiting": waiting, "trouble": trouble.or_else(|| kit.unfit()), "troubleAt": trouble_at, "pages": pages,
        "packs": packs::view(kit, &values).await, "needs": needed(state, kit).await}))
}

/// The plugins it needs that aren't here, or are off.
async fn needed(state: &State, kit: &Kit) -> Vec<String> {
    let here = if kit.feature.needs.is_empty() { Vec::new() } else { all(state).await };
    kit.feature.needs.iter().filter(|id| !here.iter().any(|kit| kit.program.id == **id && kit.works())).cloned().collect()
}

pub(super) async fn server(AxumState(state): AxumState<State>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let work = async {
        admin_only(&state, &headers, false).await?;
        Ok(reply(StatusCode::OK, server_view(&state, &kit_for_admins(&state, &id).await?).await?))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

pub(super) async fn change_server(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let work = async {
        let (_, body) = admin_body(&state, request, LIMIT).await?;
        let kit = kit_for_admins(&state, &id).await?;
        let Stored { mut settings, mut secrets, .. } = stored(&state.db, &kit).await.map_err(oops)?;
        let mut typed = Vec::new();
        fill_in(&kit.feature.server, &body["values"], |field, value| {
            if field.is_secret() { typed.push((field.id.clone(), value)); } else { put(&mut settings, field, value); }
        })?;
        for (field, secret) in typed {
            let Some(secret) = secret.as_str() else { secrets.remove(&field); continue };
            let sealed = secrets::encryption_key().and_then(|key| secrets::encrypt_secret(&key, secret));
            let Ok(sealed) = sealed else { return Err(ask::wrong("This server has no ENCRYPTION_KEY, so it can’t keep secrets.", Some(&field))) };
            secrets.insert(field, json!(sealed));
        }
        sqlx::query("INSERT INTO plugin_features(plugin_id,settings,secrets) VALUES($1,$2,$3) ON CONFLICT (plugin_id) DO UPDATE SET settings=excluded.settings,secrets=excluded.secrets")
            .bind(kit.plugin.id).bind(json!(settings)).bind(json!(secrets)).execute(&state.db).await.map_err(oops)?;
        Ok(reply(StatusCode::OK, server_view(&state, &kit).await?))
    };
    work.await.unwrap_or_else(|response: Response| response)
}
