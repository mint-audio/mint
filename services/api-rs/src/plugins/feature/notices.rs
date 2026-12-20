//! Messages of features to members. They are kept, so that nobody misses one whose app was closed.
use super::*;
use billing::member_body;

/// The same plugin can send one member this many a day.
const A_DAY: i64 = 20;
const SHOWN: i64 = 50;

/// With a picture that the app can load, and only pages this member can open.
fn shown(kit: &Kit, id: i64, admin: bool, mut data: Value) -> Value {
    data["id"] = json!(id);
    data["picture"] = json!(screen::art(&kit.plugin, &data["picture"]));
    if data["page"].as_str().is_some_and(|page| kit.page(page).is_none_or(|page| page.admin && !admin)) { (data["page"], data["item"]) = (Value::Null, Value::Null); }
    data
}

/// Keeps a message and shows it at once where an app is open. The same key counts once for a member, forever.
pub(super) async fn tell(state: &State, kit: &Kit, alias: &str, given: &Value) -> Result<(), sqlx::Error> {
    let db = &state.db;
    if !kit.feature.may_notices {
        kit.note(db, "It wanted to send a message without having asked for that.").await;
        return Ok(());
    }
    let Some((key, data)) = screen::notice(kit, given) else {
        kit.note(db, "It sent a message that Mint can’t read.").await;
        return Ok(());
    };
    let member: Option<(Uuid, bool)> = sqlx::query_as("SELECT u.id,u.role='admin' FROM plugin_members m JOIN users u ON u.id=m.user_id WHERE m.plugin_id=$1 AND m.alias=$2 AND m.enabled AND m.notices")
        .bind(kit.plugin.id).bind(alias).fetch_optional(db).await?;
    let Some((user, admin)) = member else { return Ok(()) };
    let today: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_notices WHERE plugin_id=$1 AND user_id=$2 AND at>now()-interval '1 day' AND key<>$3")
        .bind(kit.plugin.id).bind(user).bind(&key).fetch_one(db).await?;
    if today >= A_DAY {
        kit.note(db, "It sends too many messages. A member gets at most 20 a day.").await;
        return Ok(());
    }
    let id: Option<i64> = sqlx::query_scalar("INSERT INTO plugin_notices(plugin_id,user_id,key,data) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING RETURNING id")
        .bind(kit.plugin.id).bind(user).bind(key).bind(&data).fetch_optional(db).await?;
    if let Some(id) = id { publish_to(state, user, json!({"id": kit.program.id, "notice": shown(kit, id, admin, data)})).await; }
    Ok(())
}

pub(super) async fn list(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let work = async {
        let session = member(&state, &headers, false).await?;
        let kits: HashMap<Uuid, Kit> = all(&state).await.into_iter().filter(Kit::works).map(|kit| (kit.plugin.id, kit)).collect();
        let rows: Vec<(i64, Uuid, Value, DateTime<Utc>, bool, bool)> = sqlx::query_as(
            "SELECT n.id,n.plugin_id,n.data,n.at,n.seen,u.role='admin' FROM plugin_notices n JOIN plugin_members m ON m.plugin_id=n.plugin_id AND m.user_id=n.user_id AND m.enabled \
             JOIN users u ON u.id=n.user_id WHERE n.user_id=$1 AND n.plugin_id=ANY($2) ORDER BY n.at DESC,n.id DESC LIMIT $3",
        ).bind(session.user_id).bind(kits.keys().copied().collect::<Vec<_>>()).bind(SHOWN).fetch_all(&state.db).await.map_err(oops)?;
        let notices: Vec<Value> = rows.into_iter().filter_map(|(id, plugin, data, at, seen, admin)| {
            let kit = kits.get(&plugin)?;
            let mut notice = shown(kit, id, admin, data);
            (notice["feature"], notice["at"], notice["seen"]) = (json!(kit.program.id), json!(at), json!(seen));
            Some(notice)
        }).collect();
        Ok(reply(StatusCode::OK, json!({"notices": notices})))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

pub(super) async fn seen(AxumState(state): AxumState<State>, request: Request) -> Response {
    let work = async {
        let (session, body) = member_body(&state, request, 4096).await?;
        let ids: Vec<i64> = body["ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).take(200).collect();
        sqlx::query("UPDATE plugin_notices SET seen=true WHERE user_id=$1 AND NOT seen AND ($2 OR id=ANY($3))").bind(session.user_id).bind(body["all"] == true).bind(ids).execute(&state.db).await.map_err(oops)?;
        Ok(reply(StatusCode::OK, json!({"ok": true})))
    };
    work.await.unwrap_or_else(|response: Response| response)
}
