//! Plugins that are whole features of Mint: pages, cards and buttons of their own, what they hear and what they do by
//! themselves. `docs/feature-plugins.md` has the agreement. Mint always asks and the plugin answers (`ask`); what it
//! answers is read piece by piece before an app gets it (`screen`). No code of theirs runs in Mint or in an app.
mod app;
mod ask;
mod calls;
mod events;
mod fetching;
mod give;
mod host;
pub(crate) mod hosting;
pub(crate) mod imports;
mod library;
pub(crate) mod mixes;
mod news;
mod notices;
mod packs;
mod screen;
mod settings;
#[cfg(test)]
mod app_tests;
#[cfg(test)]
mod hosting_tests;
#[cfg(test)]
mod imports_tests;
#[cfg(test)]
mod own_tests;
#[cfg(test)]
mod tests;
mod ticks;
pub(super) mod voice;

use super::*;
use ask::{App, Asker};
use mint_plugin::{feature::{Question, Refusal, MAX_QUESTION}, FEATURE};
use mint_sources::{feature::{sentences, Feature}, Manifest as About};
use std::{sync::{LazyLock, RwLock}, time::Instant};
use tokio::sync::Notify;

/// Questions one plugin gets at the same time, and how long another waits for a turn.
const AT_ONCE: usize = 16;
const TURN: Duration = Duration::from_secs(2);
/// And those of one member, so that nobody can take every turn.
const AT_ONCE_EACH: usize = 4;
/// What one member can ask one plugin in a minute.
const READS: u32 = 240;
const ACTS: u32 = 60;
/// The pieces of sound and pictures that its own calls answer, which a player asks for one after the other.
const PIECES: u32 = 1_200;
const SILENT: &str = "It isn’t answering.";

pub(super) fn routes() -> Router<State> {
    use axum::routing::post;
    Router::new()
        .route("/api/features/home", get(home))
        .route("/api/features/notices", get(notices::list))
        .route("/api/features/notices/seen", post(notices::seen))
        .route("/api/features/{id}/screen/{page}", get(page))
        .route("/api/features/{id}/screen/{page}/{item}", get(page_of_item))
        .route("/api/features/{id}/panel", get(panel))
        .route("/api/features/{id}/artist", get(artist))
        .route("/api/features/{id}/companion", get(companion))
        .route("/api/features/{id}/act", post(act))
        .route("/api/features/{id}/settings", get(settings::show).put(settings::change))
        .route("/api/features/{id}/erase", post(settings::erase))
        .route("/api/features/{id}/server", get(settings::server).put(settings::change_server))
        .route("/api/features/{id}/run/{tick}", post(ticks::run_now))
        .route("/api/features/{id}/packs/{pack}", post(packs::fetch).delete(packs::stop))
        .route("/api/features/{id}/open", get(app::open))
        .route("/api/features/{id}/open/{token}/{*path}", get(app::media).options(app::may_ask))
        .route("/api/features/{id}/app/{key}/{*path}", get(app::file))
        // Where an app from before pages of plugins still goes: it opens nothing but this.
        .route("/app/mix/~app/{key}/{*path}", get(app::file_of_mix))
        .route("/api/features/{id}/host", post(hosting::ask))
        .route("/api/features/{id}/call/{*path}", axum::routing::any(calls::call))
}

// ----- which features there are ---------------------------------------------------------------------------------

/// What Mint keeps in memory about a feature while it runs.
struct Live {
    /// Its `plugin.json`, or why it can't be used. Read again after it has started anew.
    about: RwLock<Result<Arc<About>, String>>,
    feature: RwLock<Arc<Feature>>,
    slots: Arc<Semaphore>,
    /// It is there again after a while, so what waits can go now.
    back: Notify,
    /// The turns of members who are asking something.
    each: Mutex<HashMap<Uuid, Arc<Semaphore>>>,
    /// The files it is sending to apps.
    sends: calls::Sends,
    /// What Mint keeps for it is known to be its own.
    settled: AtomicBool,
    /// The name under which the files of its own pages are served now. It changes with them.
    pages: RwLock<String>,
    /// Work at set times runs one after the other.
    working: tokio::sync::Mutex<()>,
}

fn locked<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { what.lock().unwrap_or_else(|e| e.into_inner()) }

/// The small file is read where it is needed: at the start, and after the plugin was replaced.
pub(super) fn read_about(program: &mint_plugin::Plugin) -> Result<Arc<About>, String> {
    let folder = program.manifest_path().and_then(std::path::Path::parent).ok_or("The launcher doesn’t say where its plugin.json is. Update Mint.")?;
    About::read(folder).map(Arc::new).map_err(|_| "Its plugin.json can’t be read. Install it again.".to_owned())
}

impl Live {
    fn of(id: Uuid, program: &mint_plugin::Plugin) -> Arc<Self> {
        static ALL: LazyLock<Mutex<HashMap<Uuid, Arc<Live>>>> = LazyLock::new(Mutex::default);
        locked(&ALL).entry(id).or_insert_with(|| {
            let live = Self {
                about: RwLock::new(Err(String::new())), feature: RwLock::default(), slots: Arc::new(Semaphore::new(AT_ONCE)),
                back: Notify::new(), each: Mutex::default(), sends: calls::Sends::default(), settled: AtomicBool::new(false), pages: RwLock::default(), working: tokio::sync::Mutex::default(),
            };
            live.read_again(program);
            Arc::new(live)
        }).clone()
    }

    /// Whether anything is different now.
    fn read_again(&self, program: &mint_plugin::Plugin) -> bool {
        let about = read_about(program);
        let feature = about.as_ref().ok().and_then(|about| about.feature()).unwrap_or_default();
        heard::set(&program.key(), if feature.works() { feature.hears.clone() } else { Default::default() });
        *self.pages.write().unwrap_or_else(|e| e.into_inner()) = app::name_of(program, about.as_ref().ok());
        let mut kept = self.about.write().unwrap_or_else(|e| e.into_inner());
        let mut known = self.feature.write().unwrap_or_else(|e| e.into_inner());
        let told = |about: &Result<Arc<About>, String>| about.as_ref().map(|about| (about.name.clone(), about.version.clone())).map_err(Clone::clone);
        let other = told(&about) != told(&kept) || **known != feature;
        (*kept, *known) = (about, Arc::new(feature));
        other
    }
}

/// One feature as it is right now.
#[derive(Clone)]
struct Kit { plugin: Plugin, program: mint_plugin::Plugin, live: Arc<Live>, feature: Arc<Feature>, enabled: bool }

impl Kit {
    fn read(state: &State, row: &sqlx::postgres::PgRow) -> Option<Self> {
        let plugin = Plugin::read(state, row)?;
        let program = plugin.place.program.clone().filter(|program| program.does(FEATURE))?;
        let live = Live::of(plugin.id, &program);
        let feature = live.feature.read().unwrap_or_else(|e| e.into_inner()).clone();
        Some(Self { plugin, program, live, feature, enabled: row.try_get("enabled").ok()? })
    }

    /// Those that are on and that this Mint understands.
    fn works(&self) -> bool { self.enabled && self.feature.works() && self.live.settled.load(Ordering::Relaxed) }

    fn name(&self) -> String {
        let about = self.live.about.read().unwrap_or_else(|e| e.into_inner());
        about.as_ref().map_or_else(|_| self.program.name.clone(), |about| about.name.clone())
    }

    /// Why it can't be used, or what of its `plugin.json` is left out.
    fn unfit(&self) -> Option<String> {
        if let Err(why) = &*self.live.about.read().unwrap_or_else(|e| e.into_inner()) { return Some(why.clone()); }
        if self.feature.contract > mint_sources::feature::CONTRACT { return Some(format!("{}’s pages need a newer Mint.", self.name())); }
        (!self.feature.troubles.is_empty()).then(|| format!("Mint leaves out part of it: {}.", self.feature.troubles.join("; ")))
    }

    fn turns_of(&self, user: Uuid) -> Arc<Semaphore> {
        let mut each = locked(&self.live.each);
        if each.len() > 1_000 { each.retain(|_, turns| Arc::strong_count(turns) > 1); }
        each.entry(user).or_insert_with(|| Arc::new(Semaphore::new(AT_ONCE_EACH))).clone()
    }

    async fn note(&self, db: &PgPool, trouble: &str) { super::note(db, self.plugin.id, Some(&Trouble::new(trouble))).await; }

    /// It answers again. What else went wrong stays to be read for an hour.
    async fn settle(&self, db: &PgPool) {
        let _ = sqlx::query("UPDATE plugins SET trouble=NULL,trouble_at=NULL WHERE id=$1 AND trouble IS NOT NULL AND (trouble=$2 OR trouble_at<now()-interval '1 hour')")
            .bind(self.plugin.id).bind(SILENT).execute(db).await;
    }

    fn page(&self, page: &str) -> Option<&mint_sources::feature::Page> { self.feature.page(page) }
}

/// Every feature that the launcher runs, also those that are switched off.
async fn all(state: &State) -> Vec<Kit> {
    let keys: Vec<String> = state.programs.features().map(mint_plugin::Plugin::key).collect();
    if keys.is_empty() || !on() { return Vec::new(); }
    let rows = sqlx::query("SELECT * FROM plugins WHERE key=ANY($1) ORDER BY created_at,key").bind(keys).fetch_all(&state.db).await.unwrap_or_default();
    rows.iter().filter_map(|row| Kit::read(state, row)).collect()
}

async fn find(state: &State, id: &str) -> Result<Option<Kit>, sqlx::Error> {
    let Some(program) = state.programs.features().find(|program| program.id == id).filter(|_| on()) else { return Ok(None) };
    let row = sqlx::query("SELECT * FROM plugins WHERE key=$1").bind(program.key()).fetch_optional(&state.db).await?;
    Ok(row.and_then(|row| Kit::read(state, &row)))
}

/// What the session tells an app: each feature, where it shows, and what this member has not seen; and who turns the
/// singer down and who hosts the music, if anybody does. It never waits for a plugin.
pub(crate) async fn told(state: &State, user: Option<Uuid>, admin: bool) -> (Value, Value, Value) {
    timeout(IO_TIMEOUT, tell_all(state, user, admin)).await.ok().flatten().unwrap_or_else(|| (json!([]), Value::Null, Value::Null))
}

/// What plans can leave out because a feature that is on says so.
pub(crate) async fn perks(state: &State) -> Vec<mint_sources::feature::Perk> {
    all(state).await.into_iter().filter(Kit::works).flat_map(|kit| kit.feature.perks.clone()).collect()
}

async fn tell_all(state: &State, user: Option<Uuid>, admin: bool) -> Option<(Value, Value, Value)> {
    let kits: Vec<Kit> = all(state).await.into_iter().filter(Kit::works).collect();
    let user = user.filter(|_| !kits.is_empty())?;
    let off: Vec<Uuid> = sqlx::query_scalar("SELECT plugin_id FROM plugin_members WHERE user_id=$1 AND NOT enabled").bind(user).fetch_all(&state.db).await.ok()?;
    let unseen: HashMap<Uuid, i64> = sqlx::query_as::<_, (Uuid, i64)>("SELECT plugin_id,count(*) FROM plugin_notices WHERE user_id=$1 AND NOT seen GROUP BY plugin_id")
        .bind(user).fetch_all(&state.db).await.ok()?.into_iter().collect();
    let voice = voice::offered(&kits).filter(|kit| !off.contains(&kit.plugin.id)).map_or(Value::Null, voice::told);
    let host = hosting::offered(&kits).filter(|kit| !off.contains(&kit.plugin.id)).map_or(Value::Null, |kit| hosting::told(kit, &kits, &off));
    let features = kits.iter().map(|kit| {
        let feature = &kit.feature;
        let pages: Vec<Value> = feature.pages.iter().filter(|page| admin || !page.admin)
            .map(|page| json!({"id": page.id, "name": page.name, "icon": page.icon, "menu": page.menu, "admin": page.admin, "app": page.app.is_some(), "main": page.main})).collect();
        json!({"id": kit.program.id, "name": kit.name(), "icon": feature.icon, "colors": feature.colors, "on": !off.contains(&kit.plugin.id), "pages": pages, "home": feature.home,
            "panel": feature.panel.as_ref().map(|panel| json!({"name": panel.name, "icon": panel.icon})),
            "actions": feature.actions.iter().map(|action| json!({"id": action.id, "name": action.name, "icon": action.icon, "on": action.on, "opens": action.opens})).collect::<Vec<_>>(),
            "artist": feature.artist, "companion": feature.companion, "shelf": feature.shelf, "dj": feature.dj, "library": feature.may_library,
            "notices": feature.may_notices, "unseen": unseen.get(&kit.plugin.id).copied().unwrap_or_default()})
    }).collect();
    Some((features, voice, host))
}

/// What an administrator agreed to.
fn asks(kit: &Kit) -> Vec<String> {
    read_about(&kit.program).map_or_else(|_| kit.feature.asks(), |about| about.asks())
}

/// What the admin page adds to the card of a plugin that is a feature.
pub(super) fn on_card(plugin: &Plugin, program: &mint_plugin::Plugin, view: &mut Value) {
    let live = Live::of(plugin.id, program);
    let feature = live.feature.read().unwrap_or_else(|e| e.into_inner()).clone();
    let kit = Kit { plugin: plugin.clone(), program: program.clone(), live: live.clone(), feature: feature.clone(), enabled: true };
    if !program.does(mint_plugin::CATALOG) {
        view["resources"] = json!([]);
        if let Ok(about) = &*live.about.read().unwrap_or_else(|e| e.into_inner()) {
            (view["name"], view["version"], view["description"]) = (json!(about.name), json!(about.version), json!(about.description));
        }
    }
    view["feature"] = json!({"id": program.id, "icon": feature.icon, "colors": feature.colors, "asks": sentences(&asks(&kit))});
    if view["trouble"].is_null() { view["trouble"] = json!(kit.unfit()); }
}

// ----- live ------------------------------------------------------------------------------------------------------

#[cfg(test)]
static SENT: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

/// To the apps that are open. Who isn't there finds out with the next question.
async fn publish(state: &State, channel: &str, data: Value) {
    let event = json!({"type": "feature", "data": data});
    #[cfg(test)]
    locked(&SENT).push((channel.to_owned(), event.clone()));
    let _ = timeout(Duration::from_secs(2), device_poll::send(&state.redis, channel, &event.to_string())).await;
}

async fn publish_to(state: &State, user: Uuid, data: Value) { publish(state, &format!("mint:user:{user}"), data).await }

/// Every app asks for its session again, so places come and go.
async fn publish_list(state: &State) {
    mint_mcp::help::here("sing", voice::offered(&all(state).await).is_some());
    mint_mcp::help::here("mix", mixes::made_here(state).await);
    mint_mcp::help::here("dj", hosting::hosted(state).await);
    publish(state, "mint:public", json!({"list": true})).await
}

/// An administrator switched a plugin on or off.
pub(super) async fn switched(state: &State, plugin: Uuid) {
    let Some(kit) = all(state).await.into_iter().find(|kit| kit.plugin.id == plugin) else { return };
    kit.live.back.notify_waiters();
    publish_list(state).await;
}

/// Keeps what each feature needs going for as long as Mint runs.
pub(super) fn spawn(state: &State) {
    for program in state.programs.features() {
        // Also before the database answers, or what people play in that time would be lost.
        if let Ok(about) = read_about(program) {
            heard::set(&program.key(), about.feature().filter(Feature::works).map(|feature| feature.hears).unwrap_or_default());
        }
        let (state, program) = (state.clone(), program.clone());
        tokio::spawn(async move {
            let mut pause = Duration::from_secs(1);
            while !settle_in(&state, &program).await {
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(60));
            }
            publish_list(&state).await;
            tokio::join!(news::run(&state, &program.id), events::run(&state, &program.id), ticks::run(&state, &program.id), host::run(&state, &program), mixes::run(&state, &program), packs::tidy(&state, &program));
        });
    }
}

async fn settle_in(state: &State, program: &mint_plugin::Plugin) -> bool {
    let Ok(id) = seat(state, program).await else { return false };
    let known = sqlx::query_scalar::<_, Option<String>>("INSERT INTO plugin_features(plugin_id,maker) VALUES($1,$2) ON CONFLICT (plugin_id) DO UPDATE SET maker=coalesce(plugin_features.maker,excluded.maker) RETURNING maker")
        .bind(id).bind(program.maker()).fetch_one(&state.db).await;
    let Ok(known) = known else { return false };
    if let Some(maker) = program.maker().filter(|maker| known.as_deref() != Some(maker)) {
        // Somebody else's plugin that happens to have this id. Until it answers, the one before may still come back.
        if program.about().await.is_err() || begin_anew(&state.db, id, maker).await.is_err() { return false; }
    }
    let first = &program.places().first;
    if !first.is_empty() {
        // It takes over from a part of Mint that was already set up. Whatever somebody has saved since then counts.
        let taken = sqlx::query("UPDATE plugin_features SET settings=$2 WHERE plugin_id=$1 AND settings='{}'").bind(id).bind(json!(first)).execute(&state.db).await;
        if taken.is_err() { return false; }
    }
    let feature = Live::of(id, program).feature.read().unwrap_or_else(|e| e.into_inner()).clone();
    if imports::take_spotify(&state.db, id, &feature).await.is_err() { return false; }
    Live::of(id, program).settled.store(true, Ordering::Relaxed);
    true
}

/// Nothing that members, administrators or the plugin before left is for this one.
async fn begin_anew(db: &PgPool, plugin: Uuid, maker: &str) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    for table in ["plugin_events", "plugin_notices", "plugin_members", "plugin_features"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE plugin_id=$1")).bind(plugin).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO plugin_features(plugin_id,maker) VALUES($1,$2)").bind(plugin).bind(maker).execute(&mut *tx).await?;
    tx.commit().await
}

// ----- what members see ------------------------------------------------------------------------------------------

fn gone() -> Response { fail(StatusCode::NOT_FOUND, "This isn’t here any more.") }

fn item_fits(item: &str) -> bool { (1..=100).contains(&item.len()) && item.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') }

/// How much somebody asks, by the minute.
fn within_limit(plugin: Uuid, user: Uuid, limit: u32) -> bool {
    type Counts = HashMap<(Uuid, Uuid, u32), (u64, u32)>;
    static COUNTS: LazyLock<Mutex<Counts>> = LazyLock::new(Mutex::default);
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    let minute = START.elapsed().as_secs() / 60;
    let mut counts = locked(&COUNTS);
    if counts.len() > 20_000 { counts.retain(|_, (at, _)| *at == minute); }
    let (at, count) = counts.entry((plugin, user, limit)).or_insert((minute, 0));
    if *at != minute { (*at, *count) = (minute, 0); }
    *count += 1;
    *count <= limit
}

fn too_much() -> Response { fail(StatusCode::TOO_MANY_REQUESTS, "That was a lot at once. Try again in a moment.") }

/// The feature and the member, if this member may use it. An administrator who turned it off for themselves still looks
/// after it: `managing` is for its pages and buttons for administrators.
async fn admit(state: &State, user: Uuid, id: &str, limit: u32, managing: impl Fn(&Feature) -> bool) -> Result<Asker, Response> {
    let kit = find(state, id).await.map_err(oops)?.filter(Kit::works).ok_or_else(gone)?;
    let asker = Asker::new(&state.db, kit, user).await.map_err(oops)?;
    if !(asker.on || asker.admin && managing(&asker.kit.feature)) { return Err(gone()); }
    if !within_limit(asker.kit.plugin.id, user, limit) { return Err(too_much()); }
    Ok(asker)
}

/// A page that is in the `plugin.json` and for this member.
fn open_to(asker: &Asker, page: &str, item: Option<&str>) -> Result<(), Response> {
    let page = asker.kit.page(page).filter(|_| item.is_none_or(item_fits)).ok_or_else(gone)?;
    if page.admin && !asker.admin { return Err(fail(StatusCode::FORBIDDEN, "This page is for administrators.")); }
    Ok(())
}

/// The plugin answered something that isn't what was asked for.
async fn nonsense(state: &State, asker: &Asker, what: &str) -> Response {
    asker.kit.note(&state.db, &format!("Mint can’t read what it answered for {what}.")).await;
    ask::silent(&asker.kit)
}

async fn page(state: AxumState<State>, Path((id, page)): Path<(String, String)>, query: RawQuery, headers: HeaderMap) -> Response {
    show_page(&state, &id, &page, None, query, &headers).await.unwrap_or_else(|response| response)
}

async fn page_of_item(state: AxumState<State>, Path((id, page, item)): Path<(String, String, String)>, query: RawQuery, headers: HeaderMap) -> Response {
    show_page(&state, &id, &page, Some(&item), query, &headers).await.unwrap_or_else(|response| response)
}

async fn show_page(state: &State, id: &str, page: &str, item: Option<&str>, RawQuery(query): RawQuery, headers: &HeaderMap) -> Result<Response, Response> {
    let session = member(state, headers, false).await?;
    let asker = admit(state, session.user_id, id, READS, |feature| feature.page(page).is_some_and(|page| page.admin)).await?;
    open_to(&asker, page, item)?;
    let mut question = json!({"page": page});
    if let Some(item) = item { question["item"] = json!(item); }
    let answer = asker.ask(state, Question::Screen, question, &App::read(query.as_deref())).await?;
    let drawer = screen::Drawer::new(state, &asker, &answer).await.map_err(oops)?;
    match drawer.screen(&answer) {
        Some(screen) => Ok(reply(StatusCode::OK, screen)),
        None => Err(nonsense(state, &asker, &format!("the page “{page}”")).await),
    }
}

/// Every card that comes in time; the others are left out.
async fn home(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    let (app, state, user) = (App::read(query.as_deref()), &state, session.user_id);
    let kits = all(state).await.into_iter().filter(|kit| kit.works() && kit.feature.home);
    let cards = futures_util::future::join_all(kits.map(|kit| async {
        let asker = Asker::new(&state.db, kit, user).await.ok().filter(|asker| asker.on && within_limit(asker.kit.plugin.id, user, READS))?;
        let answer = asker.ask(state, Question::Home, json!({}), &app).await.ok()?;
        let card = screen::Drawer::new(state, &asker, &answer).await.ok()?.card(&answer["card"])?;
        Some(json!({"feature": asker.kit.program.id, "card": card}))
    })).await;
    reply(StatusCode::OK, json!({"cards": cards.into_iter().flatten().collect::<Vec<_>>()}))
}

/// `song` in the address: the one that plays.
fn given_song(query: Option<&str>) -> Option<Uuid> {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()).find(|(name, _)| name == "song").and_then(|(_, id)| Uuid::parse_str(&id).ok())
}

async fn panel(AxumState(state): AxumState<State>, Path(id): Path<String>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let show = async {
        let session = member(&state, &headers, false).await?;
        let asker = admit(&state, session.user_id, &id, READS, |_| false).await?;
        if asker.kit.feature.panel.is_none() { return Err(gone()); }
        let song = given_song(query.as_deref());
        let songs = ask::songs(&state, &asker, &song.into_iter().collect::<Vec<_>>()).await.map_err(oops)?;
        let Some(song) = songs.first() else { return Err(fail(StatusCode::NOT_FOUND, "That song isn’t here any more.")) };
        let answer = asker.ask(&state, Question::Panel, json!({"song": song}), &App::read(query.as_deref())).await?;
        let drawer = screen::Drawer::new(&state, &asker, &answer).await.map_err(oops)?;
        match drawer.panel(&answer) {
            Some(panel) => Ok(reply(StatusCode::OK, panel)),
            None => Err(nonsense(&state, &asker, "its place beside the player").await),
        }
    };
    show.await.unwrap_or_else(|response| response)
}

/// What a plugin has for the page of an artist, who may be in the library, in a catalog or in both: only the name is told.
async fn artist(AxumState(state): AxumState<State>, Path(id): Path<String>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let show = async {
        let session = member(&state, &headers, false).await?;
        let asker = admit(&state, session.user_id, &id, READS, |_| false).await?;
        if !asker.kit.feature.artist { return Err(gone()); }
        let name = url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes()).find(|(name, _)| name == "name").map(|(_, name)| name.trim().to_owned())
            .filter(|name| (1..=300).contains(&name.chars().count()) && !name.contains(char::is_control)).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "That artist has no name."))?;
        let answer = asker.ask(&state, Question::Artist, json!({"artist": {"name": name}}), &App::read(query.as_deref())).await?;
        let drawer = screen::Drawer::new(&state, &asker, &answer).await.map_err(oops)?;
        match drawer.panel(&answer) {
            Some(part) => Ok(reply(StatusCode::OK, part)),
            None => Err(nonsense(&state, &asker, "its part of artist pages").await),
        }
    };
    show.await.unwrap_or_else(|response| response)
}

/// The small creature beside the player, or nothing while this member has none there.
async fn companion(AxumState(state): AxumState<State>, Path(id): Path<String>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let show = async {
        let session = member(&state, &headers, false).await?;
        let asker = admit(&state, session.user_id, &id, READS, |_| false).await?;
        if !asker.kit.feature.companion { return Err(gone()); }
        // It may listen along if it hears what members play anyway, and never in a private session.
        let song = given_song(query.as_deref()).filter(|_| asker.kit.feature.hears.contains("played"));
        let song = if song.is_some() && hosting::private(&state.db, session.user_id).await.map_err(oops)? { None } else { song };
        let song = ask::songs(&state, &asker, &song.into_iter().collect::<Vec<_>>()).await.map_err(oops)?.into_iter().next();
        let answer = asker.ask(&state, Question::Companion, json!({"song": song}), &App::read(query.as_deref())).await?;
        let drawer = screen::Drawer::new(&state, &asker, &answer).await.map_err(oops)?;
        let drawn = drawer.companion(&answer["companion"]);
        if drawn.is_none() && !answer["companion"].is_null() { return Err(nonsense(&state, &asker, "its companion").await); }
        Ok(reply(StatusCode::OK, json!({"companion": drawn})))
    };
    show.await.unwrap_or_else(|response| response)
}

async fn act(AxumState(state): AxumState<State>, Path(id): Path<String>, RawQuery(query): RawQuery, request: Request) -> Response {
    let work = async {
        let (session, body) = billing::member_body(&state, request, MAX_QUESTION).await?;
        let asker = admit(&state, session.user_id, &id, ACTS, |feature| ask::manages(feature, &body)).await?;
        let question = ask::act(&state, &asker, &body).await?;
        let answer = asker.ask(&state, Question::Act, question, &App::read(query.as_deref())).await?;
        let drawer = screen::Drawer::new(&state, &asker, &answer).await.map_err(oops)?;
        Ok(reply(StatusCode::OK, drawer.reply(&answer)))
    };
    work.await.unwrap_or_else(|response: Response| response)
}
