//! The pages: a member's own choice and "Why this one?", and the administrator's settings, figures and comparison.
use super::*;
use axum::extract::{Path, Query};
use billing::{admin_body, admin_only, member, member_body};
use browser_auth::{fail, reply};

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/api/sources", get(mine).put(choose_mine))
        .route("/api/sources/songs/{track}", get(song))
        .route("/api/admin/sources", get(settings).put(change))
        .route("/api/admin/sources/stats", get(figures))
        .route("/api/admin/sources/compare", get(compared).post(compare_now).delete(compare_stop))
        .merge(versions::routes())
}

pub(super) fn oops(_: impl std::fmt::Debug) -> Response { fail(StatusCode::SERVICE_UNAVAILABLE, "Sources are unavailable. Try again later.") }

/// A source of any kind, as the apps list it.
struct Known { key: String, name: String, here: bool, volunteers: usize }

/// All that can send songs: here, ready at a volunteer's, or downloading from the owner's own server.
async fn known(state: &State) -> Vec<Known> {
    let mut all: Vec<Known> = Vec::new();
    let mut add = |key: String, name: String, here: bool| match all.iter_mut().find(|known| known.key == key) {
        Some(known) => { known.here |= here; known.volunteers += usize::from(!here); }
        None => all.push(Known { key, name, here, volunteers: usize::from(!here) }),
    };
    if let Some((program, _)) = ask::downloads(state) { add(program.key(), program.name.clone(), true); }
    if acquisition_requests::enabled() { add("lidarr".into(), "Lidarr".into(), true); }
    for plugin in plugins::supply::all(state).await { add(plugin.key().to_owned(), plugin.name().to_owned(), true); }
    for helper in ask::helpers(&state.db).await { add(helper.key, helper.name, false); }
    all
}

fn in_order<T>(rows: &mut [T], order: &[String], key: impl Fn(&T) -> &str) {
    rows.sort_by_key(|row| order.iter().position(|source| source == key(row)).unwrap_or(order.len()));
}

#[derive(Clone, Copy, Default)]
struct Total { sums: Sums, songs: i64, asked: i64, had: i64, silent: i64 }

impl Total {
    fn add(&mut self, other: &Self) {
        let (a, b) = (&mut self.sums, &other.sums);
        *a = Sums { tried: a.tried + b.tried, saved: a.saved + b.saved, start_ms: a.start_ms + b.start_ms, fetch_ms: a.fetch_ms + b.fetch_ms, bytes: a.bytes + b.bytes,
            seconds: a.seconds + b.seconds, lossless: a.lossless + b.lossless, overstated: a.overstated + b.overstated };
        (self.songs, self.asked, self.had, self.silent) = (self.songs + other.songs, self.asked + other.asked, self.had + other.had, self.silent + other.silent);
    }

    fn view(&self) -> Value {
        let sums = &self.sums;
        let share = |n: i64| (sums.saved > 0).then(|| (n as f64 / sums.saved as f64).min(1.0));
        json!({"songs": self.songs, "asked": self.asked, "had": self.had, "silent": self.silent, "tried": sums.tried, "saved": sums.saved, "bytes": sums.bytes,
            "startMs": sums.start().map(f64::round), "speed": sums.speed().map(f64::round), "bitrate": sums.bitrate().map(f64::round), "lossless": share(sums.lossless), "overstated": share(sums.overstated)})
    }
}

/// Of the last days, for each source and computer; `worker` is None for this server. Songs are all that Mint has.
async fn totals(db: &PgPool, days: i32) -> Result<HashMap<(String, Option<Uuid>), Total>, sqlx::Error> {
    let mut all: HashMap<(String, Option<Uuid>), Total> = HashMap::new();
    let rows = sqlx::query(
        "SELECT source,worker_id,sum(asked) AS asked,sum(had) AS had,sum(silent) AS silent,sum(tried) AS tried,sum(saved) AS saved,sum(start_ms)::bigint AS start_ms,sum(fetch_ms)::bigint AS fetch_ms,sum(bytes)::bigint AS bytes, \
         sum(seconds)::bigint AS seconds,sum(lossless) AS lossless,sum(overstated) AS overstated FROM source_days WHERE day>current_date-$1 GROUP BY source,worker_id",
    ).bind(days).fetch_all(db).await?;
    for row in &rows {
        let total = Total { sums: Sums::read(row)?, songs: 0, asked: row.try_get("asked")?, had: row.try_get("had")?, silent: row.try_get("silent")? };
        all.insert((row.try_get("source")?, row.try_get("worker_id")?), total);
    }
    let songs: Vec<(String, Option<Uuid>, i64)> = sqlx::query_as("SELECT source,worker_id,count(*) FROM song_choices GROUP BY source,worker_id").fetch_all(db).await?;
    for (source, worker, songs) in songs { all.entry((source, worker)).or_default().songs = songs; }
    Ok(all)
}

async fn views(state: &State) -> Result<Vec<(String, Value)>, sqlx::Error> {
    let totals = totals(&state.db, LATELY).await?;
    Ok(known(state).await.into_iter().map(|known| {
        let mut total = None::<Total>;
        for (_, one) in totals.iter().filter(|((source, _), _)| *source == known.key) { total.get_or_insert_default().add(one); }
        let view = json!({"id": known.key, "name": known.name, "here": known.here, "volunteers": known.volunteers, "stats": total.map(|total| total.view())});
        (known.key, view)
    }).collect())
}

// ---- Members ---------------------------------------------------------------------------------------------------

async fn shown(state: &State, user: Uuid) -> Result<Value, sqlx::Error> {
    let setup = Setup::read(&state.db).await?;
    let (mode, order): (Option<String>, Option<Vec<String>>) = sqlx::query_as("SELECT source_mode,source_order FROM users WHERE id=$1").bind(user).fetch_one(&state.db).await?;
    let mut sources = views(state).await?;
    sources.retain(|(key, _)| setup.on(key));
    in_order(&mut sources, &setup.order, |(key, _)| key);
    if let Some(order) = order.as_ref().filter(|_| setup.members_choose) { in_order(&mut sources, order, |(key, _)| key); }
    Ok(json!({"mode": mode, "order": order, "mayChoose": setup.members_choose, "versions": versions(state, &sources).await?, "server": {"mode": setup.mode.name(), "highest": setup.highest.name()},
        "sources": sources.into_iter().map(|(_, view)| view).collect::<Vec<_>>()}))
}

async fn mine(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    shown(&state, session.user_id).await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}

/// Whether songs may have another version than the one that plays: several plugins can send songs, or only one can and
/// some songs play from another, such as one that was switched off.
async fn versions(state: &State, sources: &[(String, Value)]) -> Result<bool, sqlx::Error> {
    let mut sources = sources.iter().map(|(key, _)| key).filter(|key| *key != "lidarr");
    let Some(only) = sources.next() else { return Ok(false) };
    if sources.next().is_some() { return Ok(true); }
    sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM tracks t LEFT JOIN song_choices c ON c.track_id=t.id WHERE {REPLACEABLE} AND {PLAYS_FROM} IS DISTINCT FROM $2)"))
        .bind(downloader(state)).bind(only).fetch_one(&state.db).await
}

/// Sources by key, each once.
fn read_order(given: &Value) -> Option<Vec<String>> {
    let mut order: Vec<String> = Vec::new();
    for source in given.as_array().filter(|order| order.len() <= 100)? {
        let source = source.as_str().filter(|source| (2..=120).contains(&source.chars().count()) && !source.chars().any(char::is_control))?;
        if !order.iter().any(|other| other == source) { order.push(source.to_owned()); }
    }
    Some(order)
}

async fn choose_mine(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, body) = match member_body(&state, request, 32 * 1024).await { Ok(given) => given, Err(response) => return response };
    match Setup::read(&state.db).await {
        Ok(setup) if setup.members_choose => {}
        Ok(_) => return fail(StatusCode::FORBIDDEN, "This server chooses for everybody."),
        Err(reason) => return oops(reason),
    }
    let (mode, order) = (body.get("mode"), body.get("order"));
    let named = mode.and_then(Value::as_str).and_then(Mode::named).map(Mode::name);
    let listed = order.filter(|order| !order.is_null()).map(read_order);
    if mode.is_some_and(|mode| !mode.is_null() && named.is_none()) || listed.as_ref().is_some_and(Option::is_none) { return fail(StatusCode::BAD_REQUEST, "Pick one of the choices."); }
    let done = sqlx::query("UPDATE users SET source_mode=CASE WHEN $2 THEN $3 ELSE source_mode END,source_order=CASE WHEN $4 THEN $5 ELSE source_order END WHERE id=$1")
        .bind(session.user_id).bind(mode.is_some()).bind(named).bind(order.is_some()).bind(listed.flatten()).execute(&state.db).await;
    if let Err(reason) = done { return oops(reason); }
    shown(&state, session.user_id).await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}

/// One answer for the apps. Whose computer it was is for administrators only.
pub(super) fn offer(kept: &Value, admin: bool) -> Value {
    json!({"source": kept["source"], "name": kept["name"], "volunteer": !kept["worker"].is_null(), "computer": if admin { kept["computer"].clone() } else { Value::Null }, "answer": kept["answer"], "quality": kept["quality"],
        "startMs": kept["startMs"], "taken": kept["taken"]})
}

async fn song(AxumState(state): AxumState<State>, Path(track): Path<Uuid>, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    let row = sqlx::query(&format!(
        "SELECT c.mode,c.reason,c.chosen_at,c.quality,c.offers,u.role='admin' AS admin FROM song_choices c JOIN tracks t ON t.id=c.track_id JOIN users u ON u.id=$2 WHERE t.id=$1 AND {}", local_track::upload_access("$2"),
    )).bind(track).bind(session.user_id).fetch_optional(&state.db).await;
    let row = match row { Ok(Some(row)) => row, Ok(None) => return fail(StatusCode::NOT_FOUND, "Mint has no note about this song."), Err(reason) => return oops(reason) };
    let admin = row.get::<bool, _>("admin");
    let mut offers = row.get::<Value, _>("offers").as_array().cloned().unwrap_or_default();
    if admin && name_computers(&state.db, &mut offers).await.is_err() { return oops(()); }
    reply(StatusCode::OK, json!({"mode": row.get::<String, _>("mode"), "reason": row.get::<String, _>("reason"), "chosenAt": row.get::<DateTime<Utc>, _>("chosen_at"), "quality": row.get::<Option<Value>, _>("quality"),
        "offers": offers.iter().map(|kept| offer(kept, admin)).collect::<Vec<_>>()}))
}

async fn names(db: &PgPool) -> Result<HashMap<String, String>, sqlx::Error> {
    Ok(sqlx::query_as::<_, (String, String)>("SELECT id::text,name FROM workers").fetch_all(db).await?.into_iter().collect())
}

async fn name_computers(db: &PgPool, offers: &mut [Value]) -> Result<(), sqlx::Error> {
    if offers.iter().all(|offer| offer["worker"].is_null()) { return Ok(()); }
    let names = names(db).await?;
    for offer in offers { offer["computer"] = json!(offer["worker"].as_str().and_then(|worker| names.get(worker))); }
    Ok(())
}

// ---- Administrators --------------------------------------------------------------------------------------------

async fn all_settings(state: &State) -> Result<Value, sqlx::Error> {
    let setup = Setup::read(&state.db).await?;
    let mut sources = views(state).await?;
    in_order(&mut sources, &setup.order, |(key, _)| key);
    let sources: Vec<Value> = sources.into_iter().map(|(key, mut view)| {
        view["on"] = json!(setup.on(&key));
        view["managed"] = json!(if key == "lidarr" { "settings" } else if key.starts_with("program:") { "launcher" } else { "plugins" });
        view
    }).collect();
    Ok(json!({"mode": setup.mode.name(), "membersChoose": setup.members_choose, "lookMs": setup.look.as_millis() as u64, "highest": setup.highest.name(),
        "whenAdded": setup.when_added.name(), "sources": sources}))
}

async fn settings(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    all_settings(&state).await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}

async fn change(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (_, body) = match admin_body(&state, request, 64 * 1024).await { Ok(given) => given, Err(response) => return response };
    let wrong = || fail(StatusCode::BAD_REQUEST, "Pick one of the choices.");
    let mode = body.get("mode").map(|mode| mode.as_str().and_then(Mode::named));
    let highest = body.get("highest").map(|highest| highest.as_str().and_then(Highest::named));
    let look = body.get("lookMs").map(|look| look.as_i64().filter(|look| (500..=10_000).contains(look)));
    let members = body.get("membersChoose").map(Value::as_bool);
    let order = body.get("order").map(read_order);
    let on = body.get("on").map(|on| on.as_object().filter(|on| on.len() <= 100 && on.iter().all(|(source, on)| (2..=120).contains(&source.chars().count()) && on.is_boolean())));
    let when_added = body.get("whenAdded").map(|when| when.as_str().and_then(better::WhenAdded::named));
    if mode == Some(None) || highest == Some(None) || look == Some(None) || members == Some(None) || order == Some(None) || on == Some(None) || when_added == Some(None) { return wrong(); }
    let write = async {
        let mut tx = state.db.begin().await?;
        sqlx::query(
            "UPDATE source_settings SET mode=coalesce($1,mode),highest=coalesce($2,highest),look_ms=coalesce($3,look_ms),members_choose=coalesce($4,members_choose), \
             versions_when_added=coalesce($5,versions_when_added),updated_at=now()",
        ).bind(mode.flatten().map(Mode::name)).bind(highest.flatten().map(Highest::name)).bind(look.flatten().map(|look| look as i32)).bind(members.flatten()).bind(when_added.flatten().map(better::WhenAdded::name))
            .execute(&mut *tx).await?;
        if let Some(order) = order.flatten() {
            sqlx::query("INSERT INTO source_places(source,place) SELECT source,place::integer FROM unnest($1::text[]) WITH ORDINALITY AS o(source,place) ON CONFLICT (source) DO UPDATE SET place=excluded.place").bind(order).execute(&mut *tx).await?;
        }
        for (source, on) in on.flatten().into_iter().flatten() {
            sqlx::query("INSERT INTO source_places(source,place,enabled) VALUES($1,1000,$2) ON CONFLICT (source) DO UPDATE SET enabled=excluded.enabled").bind(source).bind(on.as_bool()).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        // A higher limit or a source switched on may bring better copies.
        if highest.is_some() || on.is_some() { better::wake(); }
        all_settings(&state).await
    };
    write.await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}

#[derive(Deserialize)]
struct Days { days: Option<i32> }

async fn figures(AxumState(state): AxumState<State>, Query(query): Query<Days>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    let days = query.days.filter(|days| [7, 30, 90].contains(days)).unwrap_or(LATELY);
    page(&state, days).await.map_or_else(oops, |body| reply(StatusCode::OK, body))
}

async fn page(state: &State, days: i32) -> Result<Value, sqlx::Error> {
    let totals = totals(&state.db, days).await?;
    let names = names(&state.db).await?;
    let daily = sqlx::query(
        "SELECT source,to_char(day,'YYYY-MM-DD') AS day,sum(tried) AS tried,sum(saved) AS saved,sum(start_ms)::bigint AS start_ms,sum(fetch_ms)::bigint AS fetch_ms,sum(bytes)::bigint AS bytes,0::bigint AS seconds,0::bigint AS lossless,0::bigint AS overstated \
         FROM source_days WHERE day>current_date-$1 GROUP BY source,day ORDER BY day",
    ).bind(days).fetch_all(&state.db).await?;
    // Those that are gone still have their figures.
    let mut sources: Vec<(String, String)> = known(state).await.into_iter().map(|known| (known.key, known.name)).collect();
    let mut gone: Vec<&String> = totals.keys().map(|(source, _)| source).filter(|source| !sources.iter().any(|(key, _)| key == *source)).collect();
    gone.sort_unstable();
    gone.dedup();
    let gone: Vec<String> = gone.into_iter().cloned().collect();
    for key in gone { let name = name_of(state, &key).await; sources.push((key, name)); }
    in_order(&mut sources, &Setup::read(&state.db).await?.order, |(key, _)| key);
    let sources: Vec<Value> = sources.into_iter().map(|(key, name)| {
        let mut total = Total::default();
        let mut computers: Vec<(Option<Uuid>, &Total)> = totals.iter().filter(|((source, _), _)| *source == key).map(|((_, worker), one)| (*worker, one)).collect();
        computers.sort_by_key(|(worker, one)| (worker.is_some(), -one.sums.saved, *worker));
        computers.iter().for_each(|(_, one)| total.add(one));
        let computers: Vec<Value> = computers.into_iter().map(|(worker, one)| {
            let worker = worker.map(|id| json!({"id": id, "name": names.get(&id.to_string()).map_or("A former volunteer", |name| name)}));
            json!({"worker": worker, "total": one.view()})
        }).collect();
        let daily: Vec<Value> = daily.iter().filter(|row| row.get::<&str, _>("source") == key).filter_map(|row| {
            let sums = Sums::read(row).ok()?;
            Some(json!({"day": row.get::<String, _>("day"), "tried": sums.tried, "saved": sums.saved, "startMs": sums.start().map(f64::round), "speed": sums.speed().map(f64::round)}))
        }).collect();
        json!({"id": key, "name": name, "total": total.view(), "computers": computers, "daily": daily})
    }).collect();
    Ok(json!({"days": days, "sources": sources}))
}

async fn compared(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    reply(StatusCode::OK, compare::shown())
}

async fn compare_now(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (_, body) = match admin_body(&state, request, 4096).await { Ok(given) => given, Err(response) => return response };
    let given = body.get("trackIds").filter(|ids| !ids.is_null());
    let chosen: Option<Vec<Uuid>> = given.map_or(Some(Vec::new()), |ids| ids.as_array().filter(|ids| (1..=5).contains(&ids.len()))?.iter().map(|id| id.as_str()?.parse().ok()).collect());
    let Some(chosen) = chosen else { return fail(StatusCode::BAD_REQUEST, "Pick up to five songs.") };
    match compare::start(&state, chosen).await {
        Ok(()) => reply(StatusCode::OK, compare::shown()),
        Err(reason) => fail(StatusCode::CONFLICT, reason),
    }
}

async fn compare_stop(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, true).await { return response; }
    compare::stop();
    reply(StatusCode::OK, compare::shown())
}
