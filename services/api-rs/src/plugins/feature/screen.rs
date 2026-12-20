//! What a feature draws, read piece by piece and written again: an app never gets anything that Mint doesn't know, can't
//! check or wouldn't let this member do. Too much is cut and what makes no sense is left out; nothing here refuses a page.
use super::*;
use mint_sources::feature::{colors, valid_id, Field, ICONS};
use serde_json::Map;
use std::{cell::{Cell, RefCell}, collections::HashSet};

const BLOCKS: usize = 60;
/// Cards, rows, songs and whatever else lists hold, in one answer; and the songs that buttons play, which nobody sees.
const ENTRIES: usize = 300;
const PLAYED: usize = 1_000;
const LONGEST: usize = 4_000;

/// Draws one answer for one member. The songs in it are looked up together, before anything is read.
pub(super) struct Drawer<'a> {
    asker: &'a Asker,
    tracks: HashMap<Uuid, Value>,
    /// Entries of the plugin's own catalog, by what the plugin wrote.
    own: HashMap<String, Value>,
    left: Cell<usize>,
    played: Cell<usize>,
    /// A form is remembered only once everything is drawn.
    forms: RefCell<Vec<(String, Value, Vec<Field>)>>,
}

impl Drop for Drawer<'_> {
    fn drop(&mut self) {
        for (act, with, fields) in self.forms.take() { ask::remember_form(self.asker, &act, &with, fields); }
    }
}

/// Every song that is named anywhere, in the same order as they appear.
fn named<'v>(value: &'v Value, songs: &mut Vec<Uuid>, own: &mut Vec<&'v Value>) {
    match value {
        Value::Array(all) => all.iter().for_each(|one| named(one, songs, own)),
        Value::Object(all) => for (name, value) in all {
            match (name.as_str(), value) {
                ("song", Value::String(id)) => songs.extend(Uuid::parse_str(id)),
                ("songs", Value::Array(ids)) if ids.iter().any(Value::is_string) => songs.extend(ids.iter().filter_map(|id| Uuid::parse_str(id.as_str()?).ok())),
                ("own", Value::Object(_)) => own.push(value),
                _ => named(value, songs, own),
            }
        },
        _ => {}
    }
}

async fn tracks(db: &PgPool, user: Uuid, ids: &[Uuid]) -> Result<HashMap<Uuid, Value>, sqlx::Error> {
    if ids.is_empty() { return Ok(HashMap::new()); }
    let rows = sqlx::query(&format!(
        "SELECT t.id,left(t.title,1000) AS title,left(t.artist,1000) AS artist,left(nullif(t.album,''),1000) AS album,coalesce(t.duration_sec,t.existing_duration_sec) AS seconds,\
         {} AS art,coalesce(t.explicit,false) AS explicit FROM tracks t WHERE t.id=ANY($1) AND {}", crate::catalog::BROWSER_HAS_ART, ask::playable("$2"),
    )).bind(ids).bind(user).fetch_all(db).await?;
    rows.iter().map(|row| {
        let (id, artist, album): (Uuid, String, Option<String>) = (row.try_get("id")?, row.try_get("artist")?, row.try_get("album")?);
        Ok((id, json!({"id": id, "title": row.try_get::<String, _>("title")?, "artist": artist, "album": album, "thumb": row.try_get::<bool, _>("art")?.then(|| format!("/api/artwork/{id}")),
            "seconds": row.try_get::<Option<i32>, _>("seconds")?, "explicit": row.try_get::<bool, _>("explicit")?,
            "artistId": crate::catalog::artist_id(&artist), "albumId": album.as_deref().map(|album| crate::catalog::album_id(&artist, album))})))
    }).collect()
}

/// Entries of the plugin's catalog as a search shows them, written down like any that was listed.
async fn own(state: &State, asker: &Asker, given: Vec<&Value>) -> Result<HashMap<String, Value>, sqlx::Error> {
    let (plugin, db) = (&asker.kit.plugin, &state.db);
    if given.is_empty() || !asker.kit.program.does(mint_plugin::CATALOG) { return Ok(HashMap::new()); }
    let clean = clean_songs::only(db, asker.user).await;
    let found: Vec<(String, Item)> = given.into_iter().filter_map(|given| Some((given.to_string(), catalog::entry(given)?))).filter(|(_, item)| !(clean && item.is_explicit())).take(ENTRIES + PLAYED).collect();
    let items: Vec<Item> = found.iter().map(|(_, item)| item.clone()).collect();
    remember(db, plugin, &items).await?;
    let here = songs::here(db, plugin, &items).await?;
    let rows: Vec<Value> = found.iter().enumerate().map(|(at, (_, item))| {
        let mut row = search::row(plugin, item, &here);
        row["at"] = json!(at);
        row
    }).collect();
    let mut mixed = rows.clone();
    // Where another source describes it, it looks and opens like there. Two that are the same become one, so the other keeps its own look.
    mixed::rows(state, asker.user, &mut mixed).await;
    let mut shown: HashMap<u64, Value> = rows.into_iter().chain(mixed).filter_map(|mut row| { let at = row["at"].as_u64()?; row.as_object_mut()?.remove("at"); Some((at, row)) }).collect();
    Ok(found.into_iter().enumerate().filter_map(|(at, (name, _))| Some((name, shown.remove(&(at as u64))?))).collect())
}

fn object(parts: impl IntoIterator<Item = (&'static str, Option<Value>)>) -> Value {
    Value::Object(parts.into_iter().filter_map(|(name, value)| Some((name.to_owned(), value?))).collect::<Map<_, _>>())
}

/// Text without signs that don't show, cut at `most` letters.
fn text(value: &Value, most: usize) -> Option<Value> {
    let text: String = value.as_str()?.trim().chars().filter(|c| !c.is_control() || *c == '\n').take(most).collect();
    (!text.is_empty()).then(|| json!(text))
}

/// Letters that stand in lines of the same width: up to 8 lines of 24.
fn drawing(frame: &str) -> Option<String> {
    let lines: Vec<String> = frame.split('\n').take(8).map(|line| line.chars().filter(|c| !c.is_control()).take(24).collect()).collect();
    let wide = lines.iter().map(|line| line.trim_end().chars().count()).max().filter(|wide| *wide > 0)?;
    Some(lines.iter().map(|line| format!("{:<wide$}", line.chars().take(wide).collect::<String>())).collect::<Vec<_>>().join("\n"))
}

fn yes(value: &Value) -> Option<Value> { (*value == true).then_some(Value::Bool(true)) }

fn word(value: &Value, known: &[&str]) -> Option<Value> { value.as_str().filter(|word| known.contains(word)).map(|word| json!(word)) }

fn icon(value: &Value) -> Option<Value> { word(value, &ICONS).or_else(|| word(value, &["puzzle"])) }

fn tone(value: &Value) -> Option<Value> { word(value, &["plain", "accent", "good", "warn", "danger"]) }

fn pair(value: &Value) -> Option<Value> { colors(value).map(|colors| json!(colors)) }

fn within(value: &Value, low: f64, high: f64) -> Option<f64> { value.as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(low, high)) }

/// A picture of the plugin's own, by its place there. Nothing on the web, and nothing outside its folder.
pub(super) fn art(plugin: &Plugin, value: &Value) -> Option<Value> {
    let path = value.as_str().filter(|path| path.len() <= 200 && path.starts_with("art/"))?;
    let fits = |part: &str| !part.is_empty() && !part.starts_with('.') && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
    let known = [".png", ".jpg", ".jpeg", ".webp"].iter().any(|end| path.ends_with(end));
    (known && path.split('/').all(fits)).then(|| plugin.place.url.join(path).ok()).flatten().map(|url| json!(plugin.picture(url.as_str())))
}

/// An address outside Mint that a member can open.
fn outside(value: &Value) -> Option<Value> {
    let url = value.as_str().filter(|url| url.len() <= 1000)?;
    let url = Url::parse(url).ok().filter(|url| url.scheme() == "https" && url.host().is_some() && url.username().is_empty() && url.password().is_none())?;
    Some(json!(url.as_str()))
}

/// The fields of a block or a tap; those without a value aren't sent.
type Parts = Vec<(&'static str, Option<Value>)>;

impl<'a> Drawer<'a> {
    pub async fn new(state: &State, asker: &'a Asker, answer: &Value) -> Result<Self, sqlx::Error> {
        let (mut ids, mut theirs) = (Vec::new(), Vec::new());
        named(answer, &mut ids, &mut theirs);
        let mut once = HashSet::new();
        ids.retain(|id| once.insert(*id));
        ids.truncate(ENTRIES + PLAYED);
        let (tracks, own) = tokio::try_join!(tracks(&state.db, asker.user, &ids), own(state, asker, theirs))?;
        Ok(Self { asker, tracks, own, left: Cell::new(ENTRIES), played: Cell::new(PLAYED), forms: RefCell::default() })
    }

    /// The entries of a list that can be shown, as many as are left for the whole answer.
    fn list<T>(&self, given: &Value, most: usize, read: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
        let all: Vec<T> = given.as_array()?.iter().take(most).map_while(|one| (self.left.get() > 0).then_some(one)).filter_map(|one| {
            let read = read(one)?;
            self.left.set(self.left.get().checked_sub(1)?);
            Some(read)
        }).collect();
        (!all.is_empty()).then_some(all)
    }

    fn song(&self, given: &Value) -> Option<Value> {
        let note = text(&given["note"], 200);
        if let Some(id) = given["song"].as_str() {
            return Some(object([("track", Some(self.tracks.get(&Uuid::parse_str(id).ok()?)?.clone())), ("note", note)]));
        }
        let row = self.own.get(&given["own"].to_string()).filter(|row| row["kind"] == "song")?;
        Some(object([("found", Some(row.clone())), ("note", note)]))
    }

    /// Songs to play, which nobody sees in a list.
    fn songs(&self, given: &Value) -> Option<Vec<Value>> {
        let songs: Vec<Value> = given.as_array()?.iter().take(self.played.get().min(200)).filter_map(|one| self.song(one)).collect();
        self.played.set(self.played.get() - songs.len());
        (!songs.is_empty()).then_some(songs)
    }

    /// A page of this feature that this member can open.
    fn place(&self, page: &Value, item: &Value, name: &'static str) -> Option<Value> {
        let page = self.asker.kit.page(page.as_str()?).filter(|page| self.asker.admin || !page.admin)?;
        let item = match item { Value::Null => None, item => Some(json!(item.as_str().filter(|item| item_fits(item))?)) };
        Some(object([(name, Some(json!(page.id))), ("item", item)]))
    }

    /// The `act` of a button, a switch or a form.
    fn act(&self, given: &Value) -> Option<[(&'static str, Option<Value>); 3]> {
        let act = given["act"].as_str().filter(|act| ask::act_id(act) && (self.asker.admin || !ask::for_admins(act)))?;
        let with = match &given["with"] { Value::Null => None, with => Some(with.is_object().then(|| with.clone()).filter(|with| with.to_string().len() <= 2 << 10)?) };
        let first = &given["ask"];
        let asks = text(&first["title"], 200).map(|title| object([("title", Some(title)), ("text", text(&first["text"], 1000)), ("yes", text(&first["yes"], 60)), ("danger", yes(&first["danger"]))]));
        Some([("act", Some(json!(act))), ("with", with), ("ask", asks)])
    }

    /// What a tap does. `inside` a sheet there is no second one.
    fn tap(&self, given: &Value, inside: bool) -> Option<Value> {
        let has = |name: &str| !given[name].is_null();
        if has("page") { return self.place(&given["page"], &given["item"], "page"); }
        if has("link") { return self.place(&given["link"], &given["item"], "link"); }
        if has("open") { return Some(json!({"open": word(&given["open"], &["home", "search", "library", "liked", "settings"])?})); }
        if has("web") { return Some(json!({"web": outside(&given["web"])?})); }
        if has("copy") { return Some(json!({"copy": text(&given["copy"], LONGEST)?})); }
        if has("queue") { return Some(json!({"queue": self.songs(&given["queue"])?})); }
        if has("play") {
            let songs = self.songs(&given["play"])?;
            let at = given["at"].as_u64().filter(|at| *at > 0 && *at < songs.len() as u64).map(|at| json!(at));
            return Some(object([("play", Some(json!(songs))), ("at", at)]));
        }
        if has("own") {
            let row = self.own.get(&given["own"].to_string())?;
            return match row["kind"].as_str()? { "song" => None, "artist" => Some(json!({"artist": row["provider_id"]})), _ => Some(json!({"album": row["provider_id"]})) };
        }
        if has("playlist") {
            let songs: Vec<Uuid> = given["playlist"]["songs"].as_array()?.iter().filter_map(|id| Uuid::parse_str(id.as_str()?).ok()).filter(|id| self.tracks.contains_key(id)).take(500).collect();
            let name = text(&given["playlist"]["name"], 100).filter(|_| self.asker.kit.feature.may_playlists && !songs.is_empty())?;
            return Some(json!({"playlist": {"name": name, "songs": songs}}));
        }
        if has("sheet") {
            if inside { return None; }
            let blocks = self.blocks(&given["sheet"]["blocks"], true).filter(|blocks| !blocks.is_empty())?;
            return Some(json!({"sheet": {"title": text(&given["sheet"]["title"], 200)?, "blocks": blocks}}));
        }
        Some(object(self.act(given)?))
    }

    fn button(&self, given: &Value, inside: bool) -> Option<Value> {
        let tap = self.tap(&given["tap"], inside)?;
        Some(object([("label", Some(text(&given["label"], 80)?)), ("icon", icon(&given["icon"])), ("tone", word(&given["tone"], &["main", "plain", "danger"])), ("tap", Some(tap))]))
    }

    fn buttons(&self, given: &Value, most: usize, inside: bool) -> Option<Value> {
        let all: Vec<Value> = given.as_array()?.iter().take(most).filter_map(|button| self.button(button, inside)).collect();
        (!all.is_empty()).then(|| json!(all))
    }

    fn art(&self, given: &Value) -> Option<Value> { art(&self.asker.kit.plugin, given) }

    fn any_card(&self, given: &Value, inside: bool) -> Option<Value> {
        Some(object([("title", Some(text(&given["title"], 200)?)), ("text", text(&given["text"], 300)), ("kicker", text(&given["kicker"], 80)), ("picture", self.art(&given["picture"])),
            ("icon", icon(&given["icon"])), ("colors", pair(&given["colors"])), ("round", yes(&given["round"])), ("badge", text(&given["badge"], 30)),
            ("tap", self.tap(&given["tap"], inside)), ("play", self.songs(&given["play"]).map(Value::from))]))
    }

    /// The card on Home.
    pub fn card(&self, given: &Value) -> Option<Value> { self.any_card(given, false) }

    /// A row whose tap or switch this member can't use goes with it; one that never had any is only there to be read.
    fn row(&self, given: &Value, inside: bool) -> Option<Value> {
        let tap = match &given["tap"] { Value::Null => None, tap => Some(self.tap(tap, inside)?) };
        let switch = match &given["switch"] {
            Value::Null => None,
            switch => Some(object(self.act(switch)?.into_iter().chain([("on", Some(json!(switch["on"].as_bool()?)))]))),
        };
        Some(object([("title", Some(text(&given["title"], 200)?)), ("text", text(&given["text"], 500)), ("icon", icon(&given["icon"])), ("picture", self.art(&given["picture"])),
            ("value", text(&given["value"], 80)), ("badge", text(&given["badge"], 30)), ("tone", tone(&given["tone"])), ("tap", tap), ("switch", switch), ("menu", self.buttons(&given["menu"], 6, inside))]))
    }

    fn form(&self, given: &Value) -> Option<Parts> {
        let act = self.act(given)?;
        let button = text(&given["button"], 80)?;
        let mut fields: Vec<Field> = Vec::new();
        for field in given["fields"].as_array()?.iter().take(12).filter_map(|field| Field::read(field, "value").ok()) {
            if !fields.iter().any(|other| other.id == field.id) && self.left.get() > 0 {
                self.left.set(self.left.get() - 1);
                fields.push(field);
            }
        }
        if fields.is_empty() { return None; }
        let shown: Vec<Value> = fields.iter().map(|field| field.show(&field.value)).collect();
        let [(_, name), (_, with), _] = &act;
        self.forms.borrow_mut().push((name.as_ref()?.as_str()?.to_owned(), with.clone().unwrap_or_default(), fields));
        Some(act.into_iter().chain([("fields", Some(json!(shown))), ("button", Some(button))]).collect())
    }

    /// The fields of a block. `None` for one with nothing left in it; `Err` for a kind this Mint doesn't know.
    fn parts(&self, b: &Value, inside: bool) -> Result<Option<Parts>, ()> {
        let (title, said) = (|| text(&b["title"], 200), || text(&b["text"], LONGEST));
        let one = || self.button(&b["button"], inside);
        let read = || Some(match b["kind"].as_str()? {
            "hero" => vec![("kicker", text(&b["kicker"], 80)), ("title", Some(title()?)), ("text", said()), ("picture", self.art(&b["picture"])), ("round", yes(&b["round"])), ("buttons", self.buttons(&b["buttons"], 3, inside))],
            "heading" => vec![("title", Some(title()?)), ("text", said()), ("button", one())],
            "text" => vec![("text", Some(said()?))],
            "companion" => vec![("companion", Some(self.companion(&b["companion"])?))],
            "notice" => vec![("tone", tone(&b["tone"]).or_else(|| Some(json!("plain")))), ("title", title()), ("text", Some(said()?)), ("icon", icon(&b["icon"])), ("button", one())],
            "scene" => {
                let spots = self.list(&b["spots"], 24, |spot| {
                    let [x, y, w, h] = ["x", "y", "w", "h"].map(|side| within(&spot[side], 0.0, 1.0));
                    let (x, y, w, h) = (x?, y?, w?.min(1.0 - x?), h?.min(1.0 - y?));
                    let tap = self.tap(&spot["tap"], inside).filter(|_| w > 0.0 && h > 0.0)?;
                    Some(json!({"x": x, "y": y, "w": w, "h": h, "label": text(&spot["label"], 200)?, "tap": tap}))
                });
                vec![("picture", Some(self.art(&b["picture"])?)), ("ratio", Some(json!(within(&b["ratio"], 0.5, 3.0)?))), ("spots", spots.map(Value::from))]
            }
            "cards" => {
                let cards = self.list(&b["cards"], 60, |card| self.any_card(card, inside))?;
                vec![("as", word(&b["as"], &["shelf", "grid", "feature"]).or_else(|| Some(json!("shelf")))), ("title", title()), ("text", said()), ("cards", Some(json!(cards)))]
            }
            "rows" => vec![("title", title()), ("rows", Some(json!(self.list(&b["rows"], 100, |row| self.row(row, inside))?)))],
            "songs" => vec![("title", title()), ("numbered", yes(&b["numbered"])), ("songs", Some(json!(self.list(&b["songs"], 200, |song| self.song(song))?)))],
            "stats" => {
                let stats = self.list(&b["stats"], 6, |stat| Some(object([("value", Some(text(&stat["value"], 40)?)), ("label", Some(text(&stat["label"], 60)?)), ("icon", icon(&stat["icon"])), ("tone", tone(&stat["tone"]))])))?;
                vec![("stats", Some(json!(stats)))]
            }
            "progress" => {
                let part = |value: &Value| within(value, 0.0, 1.0).map(|n| json!(n));
                let live = part(&b["live"]["from"]).zip(part(&b["live"]["to"])).map(|(from, to)| json!({"from": from, "to": to}));
                let value = part(&b["value"]);
                if live.is_none() && value.is_none() { return None; }
                vec![("label", Some(text(&b["label"], 200)?)), ("text", said()), ("tone", tone(&b["tone"])), ("value", value), ("live", live)]
            }
            "bars" => {
                let bars = self.list(&b["bars"], 31, |bar| Some(object([("label", Some(text(&bar["label"], 40)?)), ("value", Some(json!(bar["value"].as_f64().filter(|n| n.is_finite() && *n >= 0.0).map(|_| bar["value"].clone())?))), ("text", text(&bar["text"], 60))])))?;
                vec![("title", title()), ("text", said()), ("bars", Some(json!(bars)))]
            }
            "tabs" => {
                if inside { return None; }
                let tabs: Vec<Value> = b["tabs"].as_array()?.iter().take(5).filter_map(|tab| {
                    let mut place = self.place(&tab["page"], &tab["item"], "page")?;
                    place["name"] = text(&tab["name"], 40)?;
                    Some(place)
                }).collect();
                vec![("tabs", Some(json!((tabs.len() > 1).then_some(tabs)?)))]
            }
            "buttons" => vec![("buttons", Some(self.buttons(&b["buttons"], 4, inside)?))],
            "form" => self.form(b)?,
            "empty" => vec![("icon", icon(&b["icon"]).or_else(|| Some(json!("puzzle")))), ("title", Some(title()?)), ("text", said()), ("button", one())],
            _ => return None,
        });
        const KNOWN: [&str; 16] = ["companion", "hero", "heading", "text", "notice", "scene", "cards", "rows", "songs", "stats", "progress", "bars", "tabs", "buttons", "form", "empty"];
        if word(&b["kind"], &KNOWN).is_none() { return Err(()); }
        Ok(read())
    }

    fn blocks(&self, given: &Value, inside: bool) -> Option<Vec<Value>> {
        let block = |b: &Value| {
            let alt = text(&b["alt"], 500);
            match self.parts(b, inside) {
                // An app that is older than this server may not know the kind yet.
                Ok(parts) => Some(object(parts?.into_iter().chain([("kind", Some(b["kind"].clone())), ("alt", alt)]))),
                Err(()) => Some(json!({"kind": "text", "text": alt?})),
            }
        };
        Some(given.as_array()?.iter().take(BLOCKS).filter_map(block).collect())
    }

    /// A page, or `None` for something that isn't one.
    pub fn screen(&self, given: &Value) -> Option<Value> {
        let blocks = self.blocks(&given["blocks"], false)?;
        let refresh = given["refresh"].as_u64().map(|seconds| json!(seconds.clamp(30, 86_400)));
        Some(object([("title", Some(text(&given["title"], 200)?)), ("colors", pair(&given["colors"])), ("tint", self.art(&given["tint"])), ("blocks", Some(json!(blocks))),
            ("more", self.buttons(&given["more"], 6, false)), ("refresh", refresh)]))
    }

    pub fn panel(&self, given: &Value) -> Option<Value> {
        Some(object([("blocks", Some(json!(self.blocks(&given["blocks"], false)?))), ("colors", pair(&given["colors"]))]))
    }

    /// A creature made of letters. It moves by showing its `frames` in turn, or those of `dance` while music plays.
    pub fn companion(&self, given: &Value) -> Option<Value> {
        let drawn = |given: &Value, most: usize| {
            let frames: Vec<String> = given.as_array().into_iter().flatten().filter_map(|frame| drawing(frame.as_str()?)).take(most).collect();
            (!frames.is_empty()).then(|| json!(frames))
        };
        let frames = |given: &Value| drawn(given, 8);
        let pace = |given: &Value, low: u64, high: u64| given.as_u64().map(|pace| json!(pace.clamp(low, high)));
        // What it does by itself now and then. With `step` it walks.
        let acts: Vec<Value> = given["acts"].as_array().into_iter().flatten()
            .filter_map(|act| Some(object([("frames", Some(drawn(&act["frames"], 16)?)), ("pace", pace(&act["pace"], 120, 5_000)), ("step", pace(&act["step"], 0, 3))]))).take(12).collect();
        let color = given["color"].as_str().filter(|color| colors(&json!([color, color])).is_some());
        let says = text(&given["say"]["text"], 140).zip(given["say"]["id"].as_str().filter(|id| (1..=80).contains(&id.len())))
            .map(|(text, id)| object([("id", Some(json!(id))), ("text", Some(text)), ("button", self.button(&given["say"]["button"], false))]));
        Some(object([("name", Some(text(&given["name"], 40)?)), ("about", text(&given["about"], 200)), ("color", color.map(|color| json!(color))), ("frames", Some(frames(&given["frames"])?)),
            ("dance", frames(&given["dance"])), ("happy", frames(&given["happy"])), ("held", frames(&given["held"])), ("acts", (!acts.is_empty()).then(|| json!(acts))),
            ("pace", pace(&given["pace"], 250, 5_000)), ("beat", pace(&given["beat"], 200, 2_000)), ("say", says),
            ("tap", self.tap(&given["tap"], false)), ("buttons", self.buttons(&given["buttons"], 2, false))]))
    }

    /// What happens after a button. Nothing readable is an answer without words.
    pub fn reply(&self, given: &Value) -> Value {
        let mut next: Vec<Value> = Vec::new();
        for tap in given["do"].as_array().into_iter().flatten().take(3) {
            // A plugin opens nothing outside Mint and presses nothing itself.
            let known = ["page", "open", "play", "queue", "playlist", "copy", "link", "sheet"].iter().any(|name| !tap[name].is_null());
            let mut next_tap = known.then(|| self.tap(tap, false)).flatten();
            // The page it was pressed on may be about something that is gone now, so Back must not lead there.
            if let Some(next) = next_tap.as_mut().filter(|next| tap["instead"] == true && !next["page"].is_null()) { next["instead"] = json!(true); }
            next.extend(next_tap);
        }
        object([("say", text(&given["say"], 200)), ("screen", self.screen(&given["screen"])), ("refresh", yes(&given["refresh"])), ("close", yes(&given["close"])),
            ("do", (!next.is_empty()).then(|| json!(next)))])
    }
}

/// A message, as a plugin sends it and as Mint keeps it; its picture is only signed when it goes out.
pub(super) fn notice(kit: &Kit, given: &Value) -> Option<(String, Value)> {
    let key = given["key"].as_str().filter(|key| (1..=200).contains(&key.len()) && !key.contains(char::is_control))?;
    let page = given["page"].as_str().filter(|page| valid_id(page) && kit.page(page).is_some());
    let item = given["item"].as_str().filter(|item| page.is_some() && item_fits(item));
    let picture = art(&kit.plugin, &given["picture"]).map(|_| given["picture"].clone());
    let data = object([("title", Some(text(&given["title"], 80)?)), ("text", text(&given["text"], 200)), ("icon", icon(&given["icon"])), ("picture", picture), ("page", page.map(|page| json!(page))), ("item", item.map(|item| json!(item)))]);
    Some((key.to_owned(), data))
}
