//! Asking a feature: what it learns about who asks, the app and the server, and what people read when it has no answer.
use super::*;
use mint_plugin::feature::Song;
use serde_json::Map;

/// The songs an album or a tap can be about.
const SONGS: usize = 100;
/// What a tap may send along.
const WITH: usize = 2 << 10;
/// A form has at most this many fields.
const FIELDS: usize = 12;
const FORMS: usize = 5_000;

/// The app that shows the answer.
pub(super) struct App { ui: u64, look: String, light: bool, wide: bool }

impl App {
    pub fn read(query: Option<&str>) -> Self {
        let given: HashMap<String, String> = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()).into_owned().collect();
        let yes = |name: &str| given.get(name).is_some_and(|value| value == "1");
        Self {
            ui: given.get("ui").and_then(|ui| ui.parse().ok()).filter(|ui| (1..1000).contains(ui)).unwrap_or(1),
            look: given.get("look").filter(|look| mint_sources::feature::valid_id(look)).cloned().unwrap_or_else(|| "plain".into()),
            light: yes("light"),
            wide: yes("wide"),
        }
    }

    fn told(&self) -> Value { json!({"ui": self.ui, "look": self.look, "light": self.light, "wide": self.wide}) }
}

/// A member at one feature. The feature knows them by `alias` and nothing else, or also by name if people agreed to that.
pub(super) struct Asker { pub kit: Kit, pub user: Uuid, pub admin: bool, pub on: bool, pub notices: bool, pub settings: Map<String, Value>, alias: String, name: String, perks: Vec<String> }

impl Asker {
    pub async fn new(db: &PgPool, kit: Kit, user: Uuid) -> Result<Self, sqlx::Error> {
        let sql = "SELECT u.name,u.role='admin' AS admin,m.alias,m.enabled,m.notices,m.settings FROM users u JOIN plugin_members m ON m.user_id=u.id AND m.plugin_id=$2 WHERE u.id=$1";
        let mut row = sqlx::query(sql).bind(user).bind(kit.plugin.id).fetch_optional(db).await?;
        if row.is_none() {
            sqlx::query(&format!("INSERT INTO plugin_members(plugin_id,user_id,alias) VALUES($1,$2,{}) ON CONFLICT (plugin_id,user_id) DO NOTHING", heard::ALIAS))
                .bind(kit.plugin.id).bind(user).execute(db).await?;
            row = sqlx::query(sql).bind(user).bind(kit.plugin.id).fetch_optional(db).await?;
        }
        let row = row.ok_or(sqlx::Error::RowNotFound)?;
        let mut perks: Vec<String> = kit.feature.perks.iter().map(|perk| perk.id.clone()).collect();
        if !perks.is_empty() {
            let access = billing::access(db, user).await?;
            perks.retain(|perk| access.has(perk));
        }
        Ok(Self {
            perks,
            user, admin: row.try_get("admin")?, on: row.try_get("enabled")?, notices: row.try_get("notices")?, settings: settings::object(row.try_get("settings")?),
            alias: row.try_get("alias")?, name: row.try_get("name")?, kit,
        })
    }

    fn who(&self) -> Value {
        let mut who = who(&self.kit, &self.alias, Some(&self.name), &self.settings);
        who["admin"] = json!(self.admin);
        if !self.kit.feature.perks.is_empty() { who["perks"] = json!(self.perks); }
        who
    }

    /// Whether this member's plan has a perk of this feature, or what they see instead.
    pub fn may(&self, perk: &str) -> Result<(), Response> {
        if self.perks.iter().any(|known| known == perk) { return Ok(()); }
        let words = self.kit.feature.perks.iter().find(|known| known.id == perk).map(|perk| perk.without.clone());
        Err(billing::upgrade(perk, words.unwrap_or_else(|| "This is not part of your plan.".into())))
    }

    /// Waits for its turn and adds to a question what every question says. The turn lasts until the answer is there.
    pub async fn begin(&self, state: &State, question: &mut Value, app: &App) -> Result<impl Sized + use<>, Response> {
        let kit = &self.kit;
        let turns = async { Ok::<_, tokio::sync::AcquireError>((kit.turns_of(self.user).acquire_owned().await?, kit.live.slots.clone().acquire_owned().await?)) };
        let Ok(Ok(turns)) = timeout(TURN, turns).await else { return Err(too_much()) };
        question["who"] = self.who();
        question["server"] = settings::for_plugin(&state.db, kit).await.map_err(oops)?;
        question["app"] = app.told();
        Ok(turns)
    }

    /// The answer, or what the app shows in its place.
    pub async fn ask(&self, state: &State, what: Question, mut question: Value, app: &App) -> Result<Value, Response> {
        let (kit, db) = (&self.kit, &state.db);
        let _turn = self.begin(state, &mut question, app).await?;
        match kit.program.feature_ask(what, &question).await {
            Ok(answer) => Ok(answer),
            Err(Refusal::Missing) => Err(fail(StatusCode::NOT_FOUND, "That isn’t here any more.")),
            Err(Refusal::Said { error, field }) => Err(wrong(&error, field.as_deref())),
            Err(Refusal::Trouble(why)) => {
                kit.note(db, unreachable(&why)).await;
                Err(silent(kit))
            }
        }
    }
}

/// A member as the feature knows them. `name` only goes along if people agreed to that.
pub(super) fn who(kit: &Kit, alias: &str, name: Option<&str>, stored: &Map<String, Value>) -> Value {
    let mut who = json!({"id": alias, "settings": settings::complete(&kit.feature.member, stored)});
    if let Some(name) = name.filter(|_| kit.feature.knows_names) { who["name"] = json!(name); }
    who
}

pub(super) fn unreachable(why: &mint_plugin::Unreachable) -> &'static str {
    use mint_plugin::Unreachable::*;
    match why {
        Transport => SILENT,
        Timeout => "It took too long to answer.",
        ResponseTooLarge => "Its answer is too large.",
        InvalidResponse => "Its answer makes no sense.",
    }
}

/// Not a fault of Mint's own, so nothing that a phone takes for a server that is gone.
pub(super) fn silent(kit: &Kit) -> Response { reply(StatusCode::FAILED_DEPENDENCY, json!({"error": format!("{} isn’t answering right now.", kit.name())})) }

/// For the person who filled something in.
pub(super) fn wrong(error: &str, field: Option<&str>) -> Response {
    let mut body = json!({"error": error});
    if let Some(field) = field { body["field"] = json!(field); }
    reply(StatusCode::UNPROCESSABLE_ENTITY, body)
}

// ----- songs ----------------------------------------------------------------------------------------------------

/// These songs the way features know them, in this order, without any this member can't play.
pub(super) async fn songs(state: &State, asker: &Asker, ids: &[Uuid]) -> Result<Vec<Song>, sqlx::Error> {
    known_songs(state, Some(asker.user), ids).await.map(|mut known| ids.iter().filter_map(|id| known.remove(id)).collect())
}

/// What this member can play.
pub(super) fn playable(user: &str) -> String {
    format!("t.stage IN ('ready','analyzing') AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL) AND {}", local_track::upload_access(user))
}

pub(super) async fn known_songs(state: &State, user: Option<Uuid>, ids: &[Uuid]) -> Result<HashMap<Uuid, Song>, sqlx::Error> {
    if ids.is_empty() { return Ok(HashMap::new()); }
    let rows = sqlx::query(&format!(
        "SELECT t.id,t.title,t.artist,t.album,coalesce(t.duration_sec,t.existing_duration_sec) AS seconds,t.artwork_url,t.mb_release_group_id,t.youtube_video_id,i.plugin_id,p.url \
         FROM tracks t LEFT JOIN plugin_items i ON t.catalog_song_key='plugin:'||i.id LEFT JOIN plugins p ON p.id=i.plugin_id WHERE t.id=ANY($1) AND ($2::uuid IS NULL OR ({}))", playable("$2"),
    )).bind(ids).bind(user).fetch_all(&state.db).await?;
    let songs = rows.iter().map(|row| async move {
        let id: Uuid = row.try_get("id")?;
        let text = |name: &str| row.try_get::<Option<String>, _>(name);
        let short = |text: Option<String>| text.map(|text| text.chars().take(1000).collect::<String>()).filter(|text| !text.is_empty());
        Ok((id, Song {
            id: id.to_string(), title: short(text("title")?).unwrap_or_default(), artist: short(text("artist")?).unwrap_or_default(), album: short(text("album")?),
            seconds: row.try_get("seconds")?, color: color_of(id, &pictures(row)?).await,
        }))
    });
    futures_util::future::join_all(songs).await.into_iter().collect()
}

/// The same songs with `file`: where the sound is on this computer, to be read and never changed.
pub(super) async fn with_files(state: &State, user: Option<Uuid>, ids: &[Uuid]) -> Result<Vec<Value>, sqlx::Error> {
    let mut known = known_songs(state, user, ids).await?;
    let rows = sqlx::query(&format!("SELECT t.id,{TRACK_MEDIA_FIELDS} FROM tracks t WHERE t.id=ANY($1)")).bind(ids).fetch_all(&state.db).await?;
    let mut files: HashMap<Uuid, std::path::PathBuf> = rows.iter().filter_map(|row| {
        let (root, file) = row_media_source(state, row).ok()?;
        let root = match root { proto::MediaRoot::Indexed => Some(&state.music_dir), proto::MediaRoot::Acquired => state.acquired_dir.as_ref() };
        Some((row.try_get("id").ok()?, root?.join(file)))
    }).collect();
    Ok(ids.iter().filter_map(|id| {
        let mut song = json!(known.remove(id)?);
        song["file"] = json!(files.remove(id)?);
        Some(song)
    }).collect())
}

/// What Mint keeps the cover of a song under, if it has been shown before.
fn pictures(row: &sqlx::postgres::PgRow) -> Result<Vec<String>, sqlx::Error> {
    let text = |name: &str| row.try_get::<Option<String>, _>(name);
    let (cover, group, video) = (text("artwork_url")?, text("mb_release_group_id")?, text("youtube_video_id")?);
    let theirs = row.try_get::<Option<Uuid>, _>("plugin_id")?.zip(text("url")?.and_then(|home| Url::parse(&home).ok())).zip(cover.as_deref())
        .and_then(|((plugin, home), cover)| Some(format!("picture:{plugin}:{}", home.join(cover).ok()?)));
    let public = public_artwork::album_candidates(cover.as_deref(), group.as_deref(), video.as_deref());
    Ok(theirs.into_iter().chain(public.into_iter().map(|url| format!("picture:{url}"))).collect())
}

/// The strongest colour of a cover that Mint has at hand. It never fetches one for this.
async fn color_of(song: Uuid, pictures: &[String]) -> Option<String> {
    static KNOWN: LazyLock<Mutex<HashMap<Uuid, String>>> = LazyLock::new(Mutex::default);
    static READING: Semaphore = Semaphore::const_new(2);
    if let Some(color) = locked(&KNOWN).get(&song) { return Some(color.clone()); }
    for key in pictures {
        let Ok(bytes) = kept::kept().get(&kept::PICTURES, key, || async { Err::<Bytes, ()>(()) }).await else { continue };
        let _turn = READING.acquire().await.ok()?;
        let Some([r, g, b]) = tokio::task::spawn_blocking(move || looks::strongest(&bytes)).await.ok().flatten() else { continue };
        let color = format!("#{r:02x}{g:02x}{b:02x}");
        let mut known = locked(&KNOWN);
        if known.len() > 20_000 { known.clear(); }
        known.insert(song, color.clone());
        return Some(color);
    }
    None
}

// ----- acts -----------------------------------------------------------------------------------------------------

pub(super) fn act_id(act: &str) -> bool { (1..=80).contains(&act.len()) && act.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)) }

/// Only administrators can send these.
pub(super) fn for_admins(act: &str) -> bool { act.starts_with("admin.") }

/// Whether a tap belongs to the work of administrators: one of their own, or anything on one of their pages.
pub(super) fn manages(feature: &Feature, body: &Value) -> bool {
    let page = body["from"]["page"].as_str().and_then(|page| feature.page(page));
    page.map_or_else(|| body["act"].as_str().is_some_and(for_admins), |page| page.admin)
}

/// The forms each member has been shown lately, so that what they fill in is checked before the plugin gets it.
type Forms = HashMap<(Uuid, Uuid, String), Vec<mint_sources::feature::Field>>;
static SHOWN: LazyLock<Mutex<Forms>> = LazyLock::new(Mutex::default);

fn form_name(act: &str, with: &Value) -> String { format!("{act} {}", if with.is_null() { json!({}) } else { with.clone() }) }

pub(super) fn remember_form(asker: &Asker, act: &str, with: &Value, fields: Vec<mint_sources::feature::Field>) {
    let mut shown = locked(&SHOWN);
    if shown.len() > FORMS { shown.clear(); }
    shown.insert((asker.kit.plugin.id, asker.user, form_name(act, with)), fields);
}

/// What somebody filled in, or a switch they moved. Mint only knows the fields of forms it has shown since it
/// started; whatever it doesn't know is still no larger than a field can be.
fn input(asker: &Asker, act: &str, with: &Value, given: &Value) -> Result<Value, Response> {
    let Some(given) = given.as_object() else { return Ok(json!({})) };
    let fields = locked(&SHOWN).get(&(asker.kit.plugin.id, asker.user, form_name(act, with))).cloned();
    if let Some(fields) = fields {
        let mut read = Map::new();
        for field in &fields {
            let value = match given.get(&field.id) {
                // One that is saved already stays as it is.
                None if field.is_secret() => continue,
                None => &field.value,
                Some(value) => value,
            };
            read.insert(field.id.clone(), field.check(value).map_err(|error| wrong(&error, Some(&field.id)))?);
        }
        return Ok(Value::Object(read));
    }
    let fits = |(id, value): (&String, &Value)| mint_sources::feature::valid_id(id) && match value {
        Value::Bool(_) | Value::Number(_) => true,
        Value::String(text) => text.chars().count() <= 2000 && !text.contains('\0'),
        _ => false,
    };
    if given.len() > FIELDS || !given.iter().all(fits) { return Err(fail(StatusCode::BAD_REQUEST, "That form can’t be sent like this.")); }
    Ok(json!(given))
}

/// What the plugin gets for a tap, or why it gets nothing.
pub(super) async fn act(state: &State, asker: &Asker, body: &Value) -> Result<Value, Response> {
    let bad = || fail(StatusCode::BAD_REQUEST, "That button doesn’t work. Load the page again.");
    let act = body["act"].as_str().filter(|act| act_id(act)).ok_or_else(bad)?;
    if for_admins(act) && !asker.admin { return Err(fail(StatusCode::FORBIDDEN, "Only administrators can do this.")); }
    let with = &body["with"];
    if !(with.is_null() || with.is_object()) || with.to_string().len() > WITH { return Err(bad()); }
    let place = body["from"]["place"].as_str().filter(|place| ["page", "home", "panel", "artist", "companion", "menu", "notice"].contains(place)).ok_or_else(bad)?;
    let mut from = json!({"place": place});
    if let Some(page) = body["from"]["page"].as_str() {
        let item = body["from"]["item"].as_str();
        open_to(asker, page, item)?;
        from["page"] = json!(page);
        if let Some(item) = item { from["item"] = json!(item); }
    }
    let press = body["press"].as_str().and_then(|press| Uuid::parse_str(press).ok()).unwrap_or_else(Uuid::new_v4);
    let mut question = json!({"act": act, "with": if with.is_null() { json!({}) } else { with.clone() }, "input": input(asker, act, with, &body["input"])?, "from": from, "press": press});
    let about = &body["about"];
    let kind = about["kind"].as_str();
    if place == "menu" {
        // An entry of a menu, for what it is meant for. Anything else comes from a sheet that such an entry opened.
        let entry = asker.kit.feature.actions.iter().find(|action| action.id == act);
        if entry.is_some_and(|entry| !kind.is_some_and(|kind| entry.on.contains(&kind))) { return Err(bad()); }
    }
    let Some(kind) = kind else { return Ok(question) };
    let ids: Vec<Uuid> = match kind {
        "song" => about["id"].as_str().or(about["songs"][0].as_str()).and_then(|id| Uuid::parse_str(id).ok()).into_iter().collect(),
        "album" => about["songs"].as_array().into_iter().flatten().filter_map(|id| Uuid::parse_str(id.as_str()?).ok()).take(SONGS).collect(),
        _ => return Err(bad()),
    };
    let songs = songs(state, asker, &ids).await.map_err(oops)?;
    let Some(first) = songs.first() else {
        return Err(fail(StatusCode::NOT_FOUND, if kind == "song" { "That song isn’t here any more." } else { "None of these songs are in Mint yet." }));
    };
    question["about"] = if kind == "song" {
        json!({"kind": kind, "song": first})
    } else {
        let title: String = about["title"].as_str().map(str::to_owned).or_else(|| first.album.clone()).unwrap_or_default().chars().filter(|c| !c.is_control()).take(300).collect();
        json!({"kind": kind, "title": title, "songs": songs})
    };
    Ok(question)
}
