//! The `feature` of a `plugin.json`: what a plugin that is a whole feature of Mint adds, hears and may
//! do. `docs/feature-plugins.md` has the contract. Nothing else reads that object.
//!
//! Reading it never fails: what makes no sense is left out and named in `troubles`. `mint source build`
//! takes only files without any.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::{packs::Pack, shows_well};

/// The version of the contract this Mint knows.
pub const CONTRACT: u64 = 1;
const LARGEST: usize = 16 << 10;

/// Mint's line icons that a plugin can name.
pub const ICONS: [&str; 53] = [
    "sprout", "flower", "leaf", "tree", "sun", "moon", "cloud", "rain", "snow", "wind", "drop", "flame", "star", "heart", "sparkles",
    "trophy", "medal", "gift", "calendar", "clock", "bell", "music", "disc", "headphones", "mic", "radio", "list", "play", "shuffle",
    "people", "person", "home", "map", "compass", "camera", "picture", "book", "pencil", "trash", "plus", "check", "settings", "shield",
    "lock", "eye", "download", "upload", "refresh", "search", "chart", "bolt", "game", "singer",
];

const WEEKDAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// The icon of this name, or the one for everything else.
pub fn icon(name: &str) -> &'static str {
    ICONS.iter().find(|known| **known == name).unwrap_or(&"puzzle")
}

/// `#rrggbb`, in small letters.
pub fn color(text: &str) -> Option<String> {
    let digits = text.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
}

/// Two colours.
pub fn colors(given: &Value) -> Option<[String; 2]> {
    match given.as_array()?.as_slice() {
        [a, b] => Some([color(a.as_str()?)?, color(b.as_str()?)?]),
        _ => None,
    }
}

/// A name for a page, a setting or anything else in the object.
pub fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// `07:30` as minutes after midnight.
pub fn time_of_day(text: &str) -> Option<u32> {
    let (hours, minutes) = text.split_once(':')?;
    let part = |text: &str, below: u32| {
        (text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse::<u32>().ok()).flatten().filter(|n| *n < below)
    };
    Some(part(hours, 24)? * 60 + part(minutes, 60)?)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feature {
    pub contract: u64,
    pub icon: &'static str,
    pub colors: Option<[String; 2]>,
    pub pages: Vec<Page>,
    pub home: bool,
    pub panel: Option<Named>,
    /// It has something for the page of an artist.
    pub artist: bool,
    /// A small creature that stays beside the player.
    pub companion: bool,
    pub actions: Vec<Action>,
    /// It has cards for the page of a playlist.
    pub shelf: bool,
    /// It plays a set by itself when somebody asks for the DJ.
    pub dj: bool,
    /// Settings of each member, and of the server.
    pub member: Vec<Field>,
    pub server: Vec<Field>,
    /// Of `played`, `liked` and `unliked`.
    pub hears: BTreeSet<String>,
    pub knows_names: bool,
    pub may_notices: bool,
    pub may_playlists: bool,
    pub schedule: Vec<Work>,
    pub services: Vec<Service>,
    /// It can turn the singer down, or have a copy of a song with the singer apart.
    pub voice: Option<Voice>,
    /// What of it a plan can leave out.
    pub perks: Vec<Perk>,
    pub may_songs: bool,
    pub may_server: bool,
    pub may_library: bool,
    pub may_save: bool,
    pub may_mixes: bool,
    /// It can ask for new songs in a member's name.
    pub may_fetch: bool,
    /// The settings of the DJ from when it was a part of Mint.
    pub may_dj: bool,
    /// The Spotify app that was set up in Mint when that was a part of it.
    pub may_spotify: bool,
    /// It chooses the music and talks between songs; Mint's players do the rest.
    pub host: Option<Host>,
    /// Plugins it makes use of when they are there, and works without.
    pub uses: BTreeSet<String>,
    /// Work it does for other plugins, and the plugins it needs for its own.
    pub gives: BTreeSet<String>,
    pub needs: BTreeSet<String>,
    /// Large files it needs, see [`crate::packs`].
    pub packs: Vec<Pack>,
    /// Wishes this Mint has no word for, so that a newer one doesn't grant them unseen.
    unknown: BTreeSet<String>,
    /// What was left out, and why.
    pub troubles: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub id: String,
    pub name: String,
    pub icon: &'static str,
    /// It has an entry in Mint's menu.
    pub menu: bool,
    /// Only administrators see it.
    pub admin: bool,
    /// The page of its `web` folder that it shows, for a page with code of its own.
    pub app: Option<String>,
    /// Its entry stands with Mint's own places, also on a phone.
    pub main: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub icon: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub icon: &'static str,
    /// Any of [`MENUS`].
    pub on: Vec<&'static str>,
    /// The page with code of its own that it opens with what was tapped, where others ask the plugin.
    pub opens: Option<String>,
}

/// What has a menu with entries of plugins. Only the first two can be asked about without a page.
pub const MENUS: [&str; 5] = ["song", "album", "artist", "playlist", "queue"];

/// The voice control of the player.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub name: String,
    pub icon: &'static str,
    /// The perk a member needs for it.
    pub perk: Option<String>,
}

/// Somebody who hosts the music.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    /// One word where Mint names it: "DJ".
    pub name: String,
    /// The card on Home: a small line, a title and a text.
    pub card: Option<[String; 3]>,
    pub voices: Option<Voices>,
}

/// Voices that run in the browser: a hidden page of the plugin's `web` folder, and the one address it may have files
/// from, which Mint's page fetches and keeps for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Voices {
    pub app: String,
    pub from: String,
}

/// `https://models.example/voices/`, and nothing that says more than a place.
fn place(given: &Value) -> Option<String> {
    let given = given.as_str()?;
    let rest = given.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let fits = given.len() <= 300 && host.contains('.') && host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && (path.is_empty() || path.ends_with('/')) && !path.contains("..") && !path.contains("//") && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    fits.then(|| given.to_owned())
}

/// Something plans can leave out. Its id stays the same for as long as somebody has a plan with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Perk {
    pub id: String,
    pub name: String,
    /// Why somebody would want it.
    pub pitch: String,
    /// What somebody reads whose plan doesn't have it.
    pub without: String,
}

/// Work at set times.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    pub id: String,
    pub name: String,
    pub when: When,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// Every so many minutes.
    Every(u32),
    /// At a minute of the day, every day or on one weekday (Monday is 0).
    At(u32, Option<u32>),
}

/// A program of its own that the plugin starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub about: String,
}

// ----- fields ---------------------------------------------------------------------------

/// Something people fill in: a setting, or a field of a form.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub help: Option<String>,
    pub needed: bool,
    pub kind: Kind,
    /// What it holds before anybody changed it; `null` for a secret.
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Switch,
    Choice(Vec<(String, String)>),
    Text { max: usize, long: bool, placeholder: Option<String> },
    Number { min: f64, max: f64, step: Option<f64>, slider: bool },
    Time,
    Secret { saved: bool },
}

const LONGEST: u64 = 2000;
const LONGEST_SECRET: usize = 500;

fn text(given: &Value, longest: usize) -> Option<String> {
    let text = given.as_str()?.trim();
    (!text.is_empty() && shows_well(text, longest)).then(|| text.to_owned())
}

/// `3.0` as `3`, as a person would write it.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9e15 { json!(n as i64) } else { json!(n) }
}

impl Field {
    /// Reads one whose first value is under `value`: `default` in a `plugin.json`, `value` in a form.
    pub fn read(given: &Value, value: &str) -> Result<Self, &'static str> {
        let id = given["id"].as_str().filter(|id| valid_id(id)).ok_or("its id is not valid")?;
        let label = text(&given["label"], 80).ok_or("it needs a label of up to 80 letters")?;
        let kind = match given["kind"].as_str().unwrap_or_default() {
            "switch" => Kind::Switch,
            "choice" => {
                let option = |option: &Value| {
                    let value = option["value"].as_str().filter(|value| value.len() <= 80 && shows_well(value, 80))?;
                    Some((value.to_owned(), text(&option["label"], 80)?))
                };
                let options: Option<Vec<_>> = given["options"].as_array().and_then(|all| all.iter().map(option).collect());
                let options = options.filter(|options| (2..=12).contains(&options.len())).ok_or("it needs 2 to 12 options with a value and a label")?;
                let values: BTreeSet<&String> = options.iter().map(|(value, _)| value).collect();
                if values.len() != options.len() {
                    return Err("two of its options have the same value");
                }
                Kind::Choice(options)
            }
            "text" => {
                let max = if given["max"].is_null() { 200 } else { given["max"].as_u64().unwrap_or_default() };
                if !(1..=LONGEST).contains(&max) {
                    return Err("its max must be 1 to 2000");
                }
                Kind::Text { max: max as usize, long: given["long"] == true, placeholder: text(&given["placeholder"], 80) }
            }
            kind @ ("number" | "slider") => {
                let (min, max) = (given["min"].as_f64(), given["max"].as_f64());
                let (Some(min), Some(max)) = (min, max) else { return Err("it needs a min and a max") };
                let step = given["step"].as_f64();
                let step_fits = given["step"].is_null() || step.is_some_and(|step| step > 0.0 && step <= max - min);
                if min >= max || !step_fits {
                    return Err("its min, max and step don't fit together");
                }
                Kind::Number { min, max, step, slider: kind == "slider" }
            }
            "time" => Kind::Time,
            "secret" => Kind::Secret { saved: given["saved"] == true },
            _ => return Err("its kind is not known"),
        };
        let mut field = Self { id: id.into(), label, help: text(&given["help"], 300), needed: given["needed"] == true, kind, value: Value::Null };
        field.value = field.first();
        if matches!(field.kind, Kind::Secret { .. }) {
            return Ok(field);
        }
        if !given[value].is_null() {
            // A form may begin empty and still want to be filled in.
            let loose = Self { needed: false, ..field.clone() };
            field.value = loose.check(&given[value]).map_err(|_| "its first value doesn't fit it")?;
        }
        Ok(field)
    }

    fn first(&self) -> Value {
        match &self.kind {
            Kind::Switch => json!(false),
            Kind::Choice(options) => json!(options[0].0),
            Kind::Text { .. } => json!(""),
            Kind::Number { min, .. } => number(*min),
            Kind::Time => json!("00:00"),
            Kind::Secret { .. } => Value::Null,
        }
    }

    pub fn is_secret(&self) -> bool {
        matches!(self.kind, Kind::Secret { .. })
    }

    /// The value as the plugin gets it, or what to tell the person who filled it in.
    pub fn check(&self, given: &Value) -> Result<Value, String> {
        let wrong = || "That doesn’t fit here.".to_owned();
        match &self.kind {
            Kind::Switch => given.as_bool().map(Value::from).ok_or_else(wrong),
            Kind::Choice(options) => {
                let given = given.as_str().ok_or_else(wrong)?;
                options.iter().any(|(value, _)| value == given).then(|| json!(given)).ok_or_else(|| "Choose one of these.".into())
            }
            Kind::Text { max, long, .. } => {
                let given = given.as_str().ok_or_else(wrong)?.replace("\r\n", "\n");
                let given = given.trim();
                self.filled(given)?;
                if given.chars().count() > *max {
                    return Err(format!("Up to {max} letters fit here."));
                }
                let fine = given.split('\n').all(|line| shows_well(&line.replace(['\t', '\u{200d}'], ""), usize::MAX)) && (*long || !given.contains('\n'));
                fine.then(|| json!(given)).ok_or_else(|| "There is a sign in it that doesn’t work here.".into())
            }
            Kind::Number { min, max, step, .. } => {
                let given = given.as_f64().filter(|n| n.is_finite()).ok_or_else(|| "That is no number.".to_owned())?;
                if given < *min || given > *max {
                    return Err(format!("It goes from {min} to {max}."));
                }
                let Some(step) = step else { return Ok(number(given)) };
                // What a slider sends is a little off now and then. Twelve places are more than anybody enters.
                let near = (min + ((given - min) / step).round() * step).min(*max);
                Ok(number((near * 1e12).round() / 1e12))
            }
            Kind::Time => {
                let given = given.as_str().filter(|given| time_of_day(given).is_some());
                given.map(|given| json!(given)).ok_or_else(|| "Give a time such as 07:30.".into())
            }
            Kind::Secret { .. } => {
                let given = given.as_str().ok_or_else(wrong)?.trim();
                self.filled(given)?;
                (given.len() <= LONGEST_SECRET && !given.contains(char::is_control)).then(|| json!(given)).ok_or_else(wrong)
            }
        }
    }

    fn filled(&self, given: &str) -> Result<(), String> {
        if self.needed && given.is_empty() { Err("This is needed.".into()) } else { Ok(()) }
    }

    /// For an app, with the value it has now. A secret only says whether there is one.
    pub fn show(&self, value: &Value) -> Value {
        let mut shown = json!({"id": self.id, "label": self.label});
        let mut set = |name: &str, value: Value| shown[name] = value;
        if let Some(help) = &self.help {
            set("help", json!(help));
        }
        if self.needed {
            set("needed", json!(true));
        }
        let kind = match &self.kind {
            Kind::Switch => "switch",
            Kind::Choice(options) => {
                set("options", options.iter().map(|(value, label)| json!({"value": value, "label": label})).collect());
                "choice"
            }
            Kind::Text { max, long, placeholder } => {
                set("max", json!(max));
                if *long {
                    set("long", json!(true));
                }
                if let Some(placeholder) = placeholder {
                    set("placeholder", json!(placeholder));
                }
                "text"
            }
            Kind::Number { min, max, step, slider } => {
                set("min", number(*min));
                set("max", number(*max));
                if let Some(step) = step {
                    set("step", number(*step));
                }
                if *slider { "slider" } else { "number" }
            }
            Kind::Time => "time",
            Kind::Secret { saved } => {
                set("saved", json!(*saved || !value.is_null()));
                "secret"
            }
        };
        set("kind", json!(kind));
        if !self.is_secret() {
            set("value", value.clone());
        }
        shown
    }
}

// ----- the object -------------------------------------------------------------------------

/// Collects the entries of one list that make sense.
struct Reader<'a> {
    given: &'a Value,
    troubles: Vec<String>,
}

impl Reader<'_> {
    fn list<T>(&mut self, at: &str, most: usize, id: fn(&T) -> &str, read: impl Fn(&Value) -> Result<T, &'static str>) -> Vec<T> {
        let Some(given) = self.given.pointer(at).filter(|given| !given.is_null()) else { return Vec::new() };
        let name = at.trim_start_matches('/').replace('/', ".");
        let Some(given) = given.as_array() else {
            self.troubles.push(format!("{name} is no list"));
            return Vec::new();
        };
        if given.len() > most {
            self.troubles.push(format!("{name} has more than {most} entries"));
        }
        let mut all: Vec<T> = Vec::new();
        for (index, entry) in given.iter().take(most).enumerate() {
            match read(entry) {
                Ok(new) if all.iter().any(|known| id(known) == id(&new)) => self.troubles.push(format!("{name}: two have the id {}", id(&new))),
                Ok(new) => all.push(new),
                Err(why) => {
                    let which = entry["id"].as_str().filter(|id| valid_id(id)).map_or_else(|| format!("number {}", index + 1), str::to_owned);
                    self.troubles.push(format!("{name}: {which} is left out, as {why}"));
                }
            }
        }
        all
    }

    /// Words of a list that are known, and the others.
    fn words(&mut self, at: &str, known: &[&str]) -> (BTreeSet<String>, BTreeSet<String>) {
        let given = &self.given[at];
        if !given.is_null() && !given.is_array() {
            self.troubles.push(format!("{at} is no list"));
        }
        let words = given.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned);
        let (known, unknown): (BTreeSet<String>, BTreeSet<String>) = words.partition(|word| known.contains(&word.as_str()));
        self.troubles.extend(unknown.iter().map(|word| format!("{at}: this Mint doesn't know {word:?}")));
        (known, unknown)
    }

    fn icon(&mut self, given: &Value, whose: &str) -> &'static str {
        let name = given.as_str().unwrap_or_default();
        let icon = icon(name);
        if !given.is_null() && icon != name {
            self.troubles.push(format!("the icon of {whose} is not one of Mint's"));
        }
        icon
    }
}

fn entry(given: &Value) -> Result<(String, String), &'static str> {
    let id = given["id"].as_str().filter(|id| valid_id(id)).ok_or("its id is not valid")?;
    Ok((id.into(), text(&given["name"], 40).ok_or("it needs a name of up to 40 letters")?))
}

impl Feature {
    pub fn read(given: &Value) -> Self {
        let mut reader = Reader { given, troubles: Vec::new() };
        if !given.is_object() {
            return Self { icon: "puzzle", troubles: vec!["it is no object".into()], ..Self::default() };
        }
        if given.to_string().len() > LARGEST {
            return Self { icon: "puzzle", troubles: vec!["it is larger than 16 KB".into()], ..Self::default() };
        }
        let contract = given["contract"].as_u64().unwrap_or_default();
        if contract == 0 {
            reader.troubles.push("it doesn't say its contract".into());
        }
        // A part that names no icon has the feature's own.
        let feature = given["icon"].as_str().unwrap_or_default();
        let own_icon = |named: &Value| icon(named.as_str().unwrap_or(feature));
        let mut pages = reader.list("/pages", 12, |page: &Page| &page.id, |given| {
            let (id, name) = entry(given)?;
            let admin = match given["for"].as_str() {
                None if given["for"].is_null() => false,
                Some("members") => false,
                Some("admins") => true,
                // Not shown to everybody by mistake.
                _ => return Err("it is for nobody this Mint knows"),
            };
            let app = match &given["app"] {
                Value::Null => None,
                app => Some(app.as_str().filter(|app| crate::web::plain(app) && app.ends_with(".html")).ok_or("its app must be a page in web, such as index.html")?.to_owned()),
            };
            let main = given["menu"] == "main";
            if main && admin {
                return Err("only a page for members stands with Mint's own places");
            }
            Ok(Page { id, name, icon: own_icon(&given["icon"]), menu: main || given["menu"] == true, admin, app, main })
        });
        for page in pages.iter_mut().filter(|page| page.main).skip(1) {
            page.main = false;
            reader.troubles.push(format!("pages: {} doesn't stand with Mint's own places, as another one does", page.id));
        }
        let mut menus = 0;
        for page in pages.iter_mut().filter(|page| page.menu) {
            menus += 1;
            if menus > 2 {
                page.menu = false;
                reader.troubles.push(format!("pages: {} gets no entry in the menu, as two others have one", page.id));
            }
        }
        let actions = reader.list("/actions", 4, |action: &Action| &action.id, |given| {
            let (id, name) = entry(given)?;
            let on: Vec<&'static str> = MENUS.into_iter().filter(|kind| given["on"].as_array().is_some_and(|on| on.iter().any(|on| on == kind))).collect();
            if on.is_empty() {
                return Err("it needs \"on\" with song or album");
            }
            let opens = match &given["opens"] {
                Value::Null => None,
                opens => {
                    let page = opens.as_str().and_then(|opens| pages.iter().find(|page| page.id == opens)).filter(|page| page.app.is_some() && !page.admin);
                    Some(page.ok_or("it opens no page with an app")?.id.clone())
                }
            };
            if opens.is_none() && on.iter().any(|kind| !["song", "album"].contains(kind)) {
                return Err("only an entry that opens a page with an app can be on artists, playlists and the queue");
            }
            Ok(Action { id, name, icon: own_icon(&given["icon"]), on, opens })
        });
        let member = reader.list("/settings/member", 20, |field: &Field| &field.id, |given| match Field::read(given, "default") {
            Ok(field) if field.is_secret() => Err("only the server has secrets"),
            field => field,
        });
        let server = reader.list("/settings/server", 20, |field: &Field| &field.id, |given| Field::read(given, "default"));
        let schedule = reader.list("/schedule", 8, |work: &Work| &work.id, |given| {
            let (id, name) = entry(given)?;
            let when = match (&given["minutes"], &given["at"]) {
                (Value::Null, at) => {
                    let at = at.as_str().and_then(time_of_day).ok_or("it needs either minutes or a time such as 04:00")?;
                    let day = match given["on"].as_str() {
                        None if given["on"].is_null() => None,
                        Some(day) => Some(WEEKDAYS.iter().position(|known| *known == day).ok_or("its day is no weekday")? as u32),
                        None => return Err("its day is no weekday"),
                    };
                    When::At(at, day)
                }
                (minutes, Value::Null) => {
                    let minutes = minutes.as_u64().filter(|minutes| (5..=1440).contains(minutes)).ok_or("its minutes must be 5 to 1440")?;
                    When::Every(minutes as u32)
                }
                _ => return Err("it needs either minutes or a time, not both"),
            };
            Ok(Work { id, name, when })
        });
        let services = reader.list("/services", 4, |service: &Service| &service.id, |given| {
            let (id, name) = entry(given)?;
            Ok(Service { id, name, about: text(&given["about"], 200).unwrap_or_default() })
        });
        let perks = reader.list("/perks", 4, |perk: &Perk| &perk.id, |given| {
            let id = given["id"].as_str().filter(|id| valid_id(id)).ok_or("its id is not valid")?;
            let words = |name: &str| text(&given[name], 120).ok_or("it needs a name, a pitch and \"without\", each of up to 120 letters");
            Ok(Perk { id: id.into(), name: words("name")?, pitch: words("pitch")?, without: words("without")? })
        });
        let voice = match &given["player"]["voice"] {
            Value::Null => None,
            voice => {
                let perk = voice["perk"].as_str().map(str::to_owned);
                match text(&voice["name"], 20) {
                    None => {
                        reader.troubles.push("player.voice needs a name of up to 20 letters".into());
                        None
                    }
                    Some(_) if perk.as_ref().is_some_and(|perk| !perks.iter().any(|known| known.id == *perk)) || !(voice["perk"].is_null() || perk.is_some()) => {
                        // Not for everybody by mistake.
                        reader.troubles.push("player.voice names a perk that isn't in perks".into());
                        None
                    }
                    Some(name) => {
                        reader.icon(&voice["icon"], "player.voice");
                        Some(Voice { name, icon: own_icon(&voice["icon"]), perk })
                    }
                }
            }
        };
        let host = match &given["player"]["host"] {
            Value::Null => None,
            host => match text(&host["name"], 20) {
                None => {
                    reader.troubles.push("player.host needs a name of up to 20 letters".into());
                    None
                }
                Some(name) => {
                    let card = match &host["card"] {
                        Value::Null => None,
                        card => {
                            let words = text(&card["kicker"], 40).zip(text(&card["title"], 60)).zip(text(&card["text"], 120)).map(|((kicker, title), text)| [kicker, title, text]);
                            if words.is_none() {
                                reader.troubles.push("player.host: its card needs a kicker, a title and a text".into());
                            }
                            words
                        }
                    };
                    let voices = match &host["voices"] {
                        Value::Null => None,
                        voices => {
                            let app = voices["app"].as_str().filter(|app| crate::web::plain(app) && app.ends_with(".html")).map(str::to_owned);
                            let voices = app.zip(place(&voices["from"])).map(|(app, from)| Voices { app, from });
                            if voices.is_none() {
                                reader.troubles.push("player.host: its voices need a page in web and an https address that ends with /".into());
                            }
                            voices
                        }
                    };
                    Some(Host { name, card, voices })
                }
            },
        };
        let packs = reader.list("/packs", 4, |pack: &Pack| &pack.id, |given| Pack::read(given, &server));
        let mut ids = |at: &str, fits: fn(&str) -> bool| -> BTreeSet<String> {
            let all = given[at].as_array().into_iter().flatten().map(|word| word.as_str().filter(|word| fits(word)).map(str::to_owned));
            let all: Vec<Option<String>> = all.collect();
            if !given[at].is_null() && (!given[at].is_array() || all.len() > 8 || all.contains(&None)) {
                reader.troubles.push(format!("{at} must be a list of up to 8 ids"));
            }
            all.into_iter().flatten().take(8).collect()
        };
        let (gives, needs, uses) = (ids("gives", valid_id), ids("needs", crate::plain), ids("uses", crate::plain));
        let panel = match &given["panel"] {
            Value::Null => None,
            panel => match text(&panel["name"], 40) {
                Some(name) => {
                    reader.icon(&panel["icon"], "panel");
                    Some(Named { name, icon: own_icon(&panel["icon"]) })
                },
                None => {
                    reader.troubles.push("panel needs a name of up to 40 letters".into());
                    None
                }
            },
        };
        for (list, entries) in [("pages", &given["pages"]), ("actions", &given["actions"])] {
            for entry in entries.as_array().into_iter().flatten() {
                reader.icon(&entry["icon"], &format!("an entry in {list}"));
            }
        }
        for action in given["actions"].as_array().into_iter().flatten() {
            for word in action["on"].as_array().into_iter().flatten().filter(|word| !MENUS.iter().any(|known| *word == known)) {
                reader.troubles.push(format!("actions: this Mint has no menu for {word}"));
            }
        }
        let (hears, hears_more) = reader.words("hears", &["played", "liked", "unliked"]);
        let (knows, knows_more) = reader.words("knows", &["names"]);
        let (may, may_more) = reader.words("may", &["notices", "playlists", "songs", "server", "library", "save-playlists", "mixes", "new-songs", "dj", "spotify"]);
        let unknown = [("hears", hears_more), ("knows", knows_more), ("may", may_more)];
        let unknown = unknown.into_iter().flat_map(|(what, words)| words.into_iter().map(move |word| format!("{what}:{word}")));
        let both = colors(&given["colors"]);
        if both.is_none() && !given["colors"].is_null() {
            reader.troubles.push("colors needs two like #1f8f5f".into());
        }
        Self {
            contract,
            icon: reader.icon(&given["icon"], "the feature"),
            colors: both,
            pages,
            home: given["home"] == true,
            panel,
            artist: given["artist"] == true,
            companion: given["companion"] == true,
            actions,
            shelf: given["shelf"] == true,
            dj: given["dj"] == true,
            member,
            server,
            hears,
            knows_names: knows.contains("names"),
            may_notices: may.contains("notices"),
            may_playlists: may.contains("playlists"),
            may_songs: may.contains("songs"),
            may_server: may.contains("server"),
            may_library: may.contains("library"),
            may_save: may.contains("save-playlists"),
            may_mixes: may.contains("mixes"),
            may_fetch: may.contains("new-songs"),
            may_dj: may.contains("dj"),
            may_spotify: may.contains("spotify"),
            host,
            uses,
            schedule,
            services,
            voice,
            perks,
            gives,
            needs,
            packs,
            unknown: unknown.filter(|word| shows_well(word, 60)).take(20).collect(),
            troubles: reader.troubles,
        }
    }

    /// Whether this Mint speaks its contract.
    pub fn works(&self) -> bool {
        self.contract == CONTRACT
    }

    pub fn page(&self, id: &str) -> Option<&Page> {
        self.pages.iter().find(|page| page.id == id)
    }

    /// What it wants, as sorted words for a signed list. [`sentences`] says them to people.
    pub fn asks(&self) -> Vec<String> {
        let mut asks = self.unknown.clone();
        let mut ask = |wanted: bool, word: &str| {
            if wanted {
                asks.insert(word.to_owned());
            }
        };
        ask(true, "data");
        ask(self.pages.iter().any(|page| !page.admin), "shows:page");
        ask(self.pages.iter().any(|page| page.admin), "shows:admin");
        ask(self.pages.iter().any(|page| page.app.is_some()), "shows:app");
        ask(self.shelf, "shows:shelf");
        ask(self.dj, "dj");
        ask(self.home, "shows:home");
        ask(self.panel.is_some(), "shows:panel");
        ask(self.artist, "shows:artist");
        ask(self.companion, "shows:companion");
        ask(!self.actions.is_empty(), "shows:actions");
        ask(self.hears.contains("played"), "hears:played");
        ask(self.hears.contains("liked") || self.hears.contains("unliked"), "hears:liked");
        ask(self.knows_names, "knows:names");
        ask(self.may_notices, "may:notices");
        ask(self.may_playlists, "may:playlists");
        ask(self.may_songs, "may:songs");
        ask(self.may_server, "may:server");
        ask(self.may_library, "may:library");
        ask(self.may_save, "may:save-playlists");
        ask(self.may_mixes, "may:mixes");
        ask(self.may_fetch, "may:new-songs");
        ask(self.may_dj, "may:dj");
        ask(self.may_spotify, "may:spotify");
        ask(self.host.is_some(), "hosts");
        if let Some(from) = self.host.as_ref().and_then(|host| host.voices.as_ref()).and_then(|voices| voices.from.split('/').nth(2)) {
            ask(true, &format!("voices:{from}"));
        }
        for id in &self.uses {
            ask(true, &format!("uses:{id}"));
        }
        ask(!self.schedule.is_empty(), "schedule");
        ask(self.voice.is_some(), "shows:voice");
        ask(!self.packs.is_empty(), "packs");
        for word in &self.gives {
            ask(true, &format!("gives:{word}"));
        }
        for id in &self.needs {
            ask(true, &format!("needs:{id}"));
        }
        for service in &self.services {
            ask(true, &format!("service:{}", service.id));
        }
        asks.into_iter().collect()
    }
}

const SAYS: [(&str, &str); 23] = [
    ("shows:companion", "Keeps a small companion on the screen, beside the player."),
    ("shows:artist", "Adds a part to the pages of artists. It learns whose page a member opens."),
    ("shows:app", "Has pages with code of its own, which can play sound. They run sealed off from the rest of Mint."),
    ("hosts", "Hosts the music: it chooses songs for members and talks between them, on every device. It learns how each song went down."),
    ("shows:voice", "Adds a button to the lyrics that turns the singer down."),
    ("shows:admin", "Adds a page for administrators."),
    ("hears:played", "Learns which songs members play. Never during a private session."),
    ("hears:liked", "Learns which songs members like."),
    ("knows:names", "Sees members’ names."),
    ("may:notices", "Can send members messages in the app."),
    ("may:playlists", "Can offer members a playlist to save."),
    ("dj", "Plays a set of its own when somebody asks for the DJ."),
    ("may:library", "Sees which playlists members have, what they like and what they play. It learns nothing from private sessions."),
    ("may:save-playlists", "Can save playlists for members when they ask for it."),
    ("may:mixes", "Takes over the mixes that Mint itself kept until now."),
    ("may:new-songs", "Can ask for new songs in a member’s name, as if they had pressed the button."),
    ("may:dj", "Takes over the settings of the DJ that was a part of Mint, with the keys of its voice and its writer."),
    ("may:spotify", "Takes over the Spotify app that was set up in Mint, with its keys."),
    ("may:songs", "Can read the files of songs that members play."),
    ("may:server", "Sees how much room is left on this server."),
    ("packs", "Can download large files for itself, such as models. Mint says first how large they are."),
    ("schedule", "Does some work by itself at set times."),
    ("data", "Keeps its own data on this server."),
];

/// [`Feature::asks`] for people who decide about it, also for a list from a newer Mint. The word `link` has sentences of
/// its own: [`crate::link::sentences`].
pub fn sentences(asks: &[String]) -> Vec<String> {
    let has = |word: &str| asks.iter().any(|ask| ask == word);
    let places = [("shows:page", "pages"), ("shows:home", "a card on Home"), ("shows:panel", "a tab in now playing"), ("shows:actions", "entries in song menus"), ("shows:shelf", "cards on playlists")];
    let places: Vec<&str> = places.into_iter().filter(|(word, _)| has(word)).map(|(_, name)| name).collect();
    let mut said = Vec::new();
    if let Some((last, others)) = places.split_last() {
        let others = others.join(", ");
        said.push(if others.is_empty() { format!("Adds {last}.") } else { format!("Adds {others} and {last}.") });
    }
    let (most, data) = SAYS.split_at(SAYS.len() - 1);
    let say = |pairs: &[(&str, &str)]| pairs.iter().filter(|(word, _)| has(word)).map(|(_, text)| (*text).to_owned()).collect::<Vec<_>>();
    said.extend(say(most));
    let spelled = |id: &str| {
        let name = id.replace(['-', '_'], " ");
        let mut letters = name.chars();
        letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect::<String>()
    };
    for ask in asks {
        if let Some(id) = ask.strip_prefix("service:") {
            said.push(format!("Runs another program: {}.", spelled(id)));
        } else if let Some(work) = ask.strip_prefix("gives:") {
            said.push(format!("Does work for other plugins: {work}."));
        } else if let Some(id) = ask.strip_prefix("needs:") {
            said.push(format!("Works together with another plugin: {}.", spelled(id)));
        } else if let Some(id) = ask.strip_prefix("uses:") {
            said.push(format!("Makes use of another plugin if it is there: {}.", spelled(id)));
        } else if let Some(host) = ask.strip_prefix("links:") {
            said.push(format!("Reads links to {host} that members paste."));
        } else if let Some(host) = ask.strip_prefix("signs-in:") {
            said.push(format!("Members can sign in at {host} and pick from their own library there."));
        } else if let Some(host) = ask.strip_prefix("voices:") {
            said.push(format!("Browsers can download a voice for it from {host}. It speaks there and nothing is sent away."));
        } else if ask != crate::link::DOES && !ask.starts_with("shows:") && !SAYS.iter().any(|(word, _)| word == ask) {
            said.push(format!("Wants something this Mint doesn’t know yet: {ask}."));
        }
    }
    said.extend(say(data));
    said
}

/// What the new version wants that the old one didn't.
pub fn new_asks(old: &[String], new: &[String]) -> Vec<String> {
    new.iter().filter(|ask| !old.contains(ask)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The manifest in `docs/feature-plugins.md`.
    fn sample() -> Value {
        serde_json::from_str(include_str!("../tests/feature-manifest.json")).unwrap()
    }

    #[test]
    fn the_manifest_of_the_contract_reads() {
        let feature = Feature::read(&sample()["feature"]);
        assert_eq!(feature.troubles, [""; 0]);
        assert!(feature.works() && feature.home);
        assert_eq!((feature.icon, feature.pages.len(), feature.actions.len(), feature.schedule.len()), ("flower", 6, 2, 3));
        assert_eq!((feature.pages[1].icon, feature.panel.as_ref().unwrap().icon), ("flower", "sprout"), "a page that names no icon has the feature's");
        assert!(feature.page("manage").unwrap().admin && !feature.page("garden").unwrap().admin);
        assert_eq!((feature.member.len(), feature.server.len()), (4, 4));
        assert_eq!(feature.schedule[1].when, When::At(240, None));
        assert_eq!(feature.schedule[2].when, When::At(1080, Some(6)));
        assert_eq!(feature.server[1].value, json!(3));
        assert_eq!(
            feature.asks(),
            [
                "data", "hears:liked", "hears:played", "knows:names", "may:notices", "may:playlists", "schedule", "service:painter", "shows:actions",
                "shows:admin", "shows:home", "shows:page", "shows:panel"
            ]
        );
        assert_eq!(
            sentences(&feature.asks()),
            [
                "Adds pages, a card on Home, a tab in now playing and entries in song menus.",
                "Adds a page for administrators.",
                "Learns which songs members play. Never during a private session.",
                "Learns which songs members like.",
                "Sees members’ names.",
                "Can send members messages in the app.",
                "Can offer members a playlist to save.",
                "Does some work by itself at set times.",
                "Runs another program: Painter.",
                "Keeps its own data on this server.",
            ]
        );
    }

    #[test]
    fn what_breaks_a_rule_is_left_out_and_named() {
        let many = |count: usize, entry: fn(usize) -> Value| (0..count).map(entry).collect::<Value>();
        let page = |n: usize| json!({"id": format!("p{n}"), "name": "P"});
        // Where, what, the words that tell, and what is left of the pages, actions, settings, schedule and services.
        let cases = [
            ("/icon", json!("rocket"), "icon of the feature", [6, 2, 8, 3, 1]),
            ("/colors", json!(["#1f8f5f"]), "colors needs two", [6, 2, 8, 3, 1]),
            ("/colors/0", json!("green"), "colors needs two", [6, 2, 8, 3, 1]),
            ("/pages", many(13, page), "more than 12", [12, 2, 8, 3, 1]),
            ("/pages", json!("garden"), "no list", [0, 2, 8, 3, 1]),
            ("/pages/1/id", json!("Plant"), "id is not valid", [5, 2, 8, 3, 1]),
            ("/pages/1/id", json!("a".repeat(41)), "id is not valid", [5, 2, 8, 3, 1]),
            ("/pages/1/id", json!("garden"), "two have the id garden", [5, 2, 8, 3, 1]),
            ("/pages/1/name", json!("x".repeat(41)), "name of up to 40", [5, 2, 8, 3, 1]),
            ("/pages/1/name", json!("\u{202e}x"), "name of up to 40", [5, 2, 8, 3, 1]),
            ("/pages/5/for", json!("owners"), "nobody this Mint knows", [5, 2, 8, 3, 1]),
            ("/panel/name", json!(""), "panel needs a name", [6, 2, 8, 3, 1]),
            ("/actions/0/on", json!(["station"]), "with song or album", [6, 1, 8, 3, 1]),
            ("/actions/0/on", json!(["song", "station"]), "no menu for \"station\"", [6, 2, 8, 3, 1]),
            ("/actions/0/on", json!(["song", "artist"]), "only an entry that opens a page", [6, 1, 8, 3, 1]),
            ("/actions/0/opens", json!("garden"), "opens no page with an app", [6, 1, 8, 3, 1]),
            ("/pages/0/app", json!("../index.html"), "must be a page in web", [5, 2, 8, 3, 1]),
            ("/pages/0/app", json!("app.js"), "must be a page in web", [5, 2, 8, 3, 1]),
            ("/settings/member/0/kind", json!("secret"), "only the server has secrets", [6, 2, 7, 3, 1]),
            ("/settings/member/1/options", json!([{"value": "real", "label": "x"}]), "2 to 12 options", [6, 2, 7, 3, 1]),
            ("/settings/member/1/options/1/value", json!("real"), "same value", [6, 2, 7, 3, 1]),
            ("/settings/member/1/default", json!("dusk"), "first value doesn't fit", [6, 2, 7, 3, 1]),
            ("/settings/member/0/max", json!(2001), "1 to 2000", [6, 2, 7, 3, 1]),
            ("/settings/server/1/max", json!(1), "don't fit together", [6, 2, 7, 3, 1]),
            ("/settings/server/1/step", json!(-1), "don't fit together", [6, 2, 7, 3, 1]),
            ("/settings/server/1/kind", json!("dial"), "kind is not known", [6, 2, 7, 3, 1]),
            ("/schedule/0/minutes", json!(4), "5 to 1440", [6, 2, 8, 2, 1]),
            ("/schedule/1/at", json!("25:00"), "either minutes or a time", [6, 2, 8, 2, 1]),
            ("/schedule/1/minutes", json!(30), "not both", [6, 2, 8, 2, 1]),
            ("/schedule/2/on", json!("someday"), "no weekday", [6, 2, 8, 2, 1]),
            ("/services/0/name", json!(null), "name of up to 40", [6, 2, 8, 3, 0]),
            ("/hears", json!(["played", "downloaded"]), "doesn't know \"downloaded\"", [6, 2, 8, 3, 1]),
            ("/may", json!(["notices", "delete"]), "doesn't know \"delete\"", [6, 2, 8, 3, 1]),
        ];
        for (path, value, why, left) in cases {
            let mut given = sample()["feature"].clone();
            match given.pointer_mut(path) {
                Some(at) => *at = value,
                None => {
                    let (parent, name) = path.rsplit_once('/').unwrap();
                    given.pointer_mut(parent).unwrap()[name] = value;
                }
            }
            let feature = Feature::read(&given);
            assert!(feature.troubles.iter().any(|trouble| trouble.contains(why)), "{path}: {:?}", feature.troubles);
            let counts = [feature.pages.len(), feature.actions.len(), feature.member.len() + feature.server.len(), feature.schedule.len(), feature.services.len()];
            assert_eq!(counts, left, "{path}");
            assert!(feature.works(), "the rest still works");
        }
        let menus = json!({"contract": 1, "pages": (0..3).map(|n| json!({"id": format!("p{n}"), "name": "P", "menu": true})).collect::<Vec<_>>()});
        let feature = Feature::read(&menus);
        assert_eq!(feature.pages.iter().map(|page| page.menu).collect::<Vec<_>>(), [true, true, false]);
        let concerts = Feature::read(&json!({"contract": 1, "artist": true}));
        assert!(concerts.works() && concerts.artist && concerts.troubles.is_empty(), "a feature needs no page");
        assert_eq!(sentences(&concerts.asks()), ["Adds a part to the pages of artists. It learns whose page a member opens.", "Keeps its own data on this server."]);
        let pet = Feature::read(&json!({"contract": 1, "companion": true}));
        assert!(pet.works() && pet.companion && pet.troubles.is_empty());
        assert_eq!(sentences(&pet.asks()), ["Keeps a small companion on the screen, beside the player.", "Keeps its own data on this server."]);
        let apps = json!({"contract": 1, "pages": [{"id": "mix", "name": "Mix", "menu": "main", "app": "index.html"}, {"id": "b", "name": "B", "menu": "main"}],
            "actions": [{"id": "mix", "name": "Mix it", "on": ["song", "artist", "playlist", "queue"], "opens": "mix"}], "dj": true, "shelf": true, "may": ["library", "save-playlists", "mixes"]});
        let feature = Feature::read(&apps);
        assert_eq!((feature.pages[0].app.as_deref(), feature.pages[0].main, feature.pages[1].main, feature.pages[1].menu), (Some("index.html"), true, false, true));
        assert_eq!((feature.actions[0].opens.as_deref(), feature.actions[0].on.len(), feature.troubles.len()), (Some("mix"), 4, 1));
        assert_eq!(feature.asks(), ["data", "dj", "may:library", "may:mixes", "may:save-playlists", "shows:actions", "shows:app", "shows:page", "shows:shelf"]);
        assert!(sentences(&feature.asks()).iter().any(|said| said.contains("sealed off")));
        for nonsense in [json!("x"), json!([]), json!({"contract": 1, "icon": "x".repeat(LARGEST)}), json!({}), json!({"contract": 2})] {
            let feature = Feature::read(&nonsense);
            assert!(!feature.works() && feature.pages.is_empty(), "{nonsense}");
        }
    }

    #[test]
    fn a_feature_can_bring_a_voice_control_perks_packs_and_work_for_others() {
        let given = json!({
            "contract": 1, "icon": "singer", "player": {"voice": {"name": "Sing", "perk": "sing"}},
            "perks": [{"id": "sing", "name": "Sing", "pitch": "Sing it yourself.", "without": "Singing is not part of your plan."}],
            "settings": {"server": [{"id": "way", "kind": "choice", "label": "Way", "options": [{"value": "none", "label": "None"}, {"value": "big", "label": "Big"}]}]},
            "packs": [{"id": "big", "name": "Big", "when": {"way": "big"}, "files": [{"url": "https://example.test/a", "sha256": "a".repeat(64), "bytes": 5, "to": "a"}]}],
            "may": ["songs", "server"], "gives": ["parts"], "needs": ["free-music"],
        });
        let feature = Feature::read(&given);
        assert_eq!(feature.troubles, [""; 0]);
        assert_eq!(feature.voice, Some(Voice { name: "Sing".into(), icon: "singer", perk: Some("sing".into()) }));
        assert_eq!(feature.asks(), ["data", "gives:parts", "may:server", "may:songs", "needs:free-music", "packs", "shows:voice"]);
        assert_eq!(sentences(&feature.asks()), [
            "Adds a button to the lyrics that turns the singer down.", "Can read the files of songs that members play.", "Sees how much room is left on this server.",
            "Can download large files for itself, such as models. Mint says first how large they are.", "Does work for other plugins: parts.",
            "Works together with another plugin: Free music.", "Keeps its own data on this server.",
        ]);
        for (at, value, why) in [
            ("/player/voice/name", json!(""), "player.voice needs a name"), ("/player/voice/perk", json!("other"), "isn't in perks"), ("/player/voice/perk", json!(true), "isn't in perks"),
            ("/perks/0/without", json!(null), "\"without\""), ("/packs/0/when", json!({}), "names no choice"), ("/gives", json!("parts"), "gives must be"), ("/needs/0", json!("../x"), "needs must be"),
        ] {
            let mut given = given.clone();
            *given.pointer_mut(at).unwrap_or(&mut Value::Null) = value.clone();
            if at == "/player/voice/perk" { given["player"]["voice"]["perk"] = value; }
            let feature = Feature::read(&given);
            assert!(feature.works() && feature.troubles.iter().any(|trouble| trouble.contains(why)), "{at}: {:?}", feature.troubles);
        }
        assert!(Feature::read(&json!({"contract": 1})).voice.is_none());
    }

    #[test]
    fn a_feature_can_host_the_music() {
        let given = json!({
            "contract": 1, "icon": "disc", "colors": ["#1270e0", "#07357a"], "uses": ["mix"], "may": ["library", "new-songs", "dj"],
            "player": {"host": {"name": "DJ", "card": {"kicker": "Your DJ", "title": "Play me something", "text": "A mix"}, "voices": {"app": "voice.html", "from": "https://models.example/a-b/main/"}}},
        });
        let feature = Feature::read(&given);
        assert_eq!(feature.troubles, [""; 0]);
        let host = feature.host.as_ref().unwrap();
        assert_eq!((host.name.as_str(), host.card.as_ref().unwrap()[1].as_str()), ("DJ", "Play me something"));
        assert_eq!(feature.asks(), ["data", "hosts", "may:dj", "may:library", "may:new-songs", "uses:mix", "voices:models.example"]);
        let said = sentences(&feature.asks());
        assert!(said.contains(&"Makes use of another plugin if it is there: Mix.".to_owned()) && said.iter().any(|said| said.contains("from models.example")), "{said:?}");
        for (at, value, why) in [
            ("/player/host/name", json!("x".repeat(21)), "player.host needs a name"), ("/player/host/card/title", json!(""), "its card needs"),
            ("/player/host/voices/app", json!("voice.js"), "a page in web"), ("/uses/0", json!("../x"), "uses must be"),
        ].into_iter().chain(["http://models.example/", "https://models.example/a", "https://models.example", "https://a:b@c.example/", "https://localhost/", "https://models.example/../", "https://models.example/?a/"].map(|from| ("/player/host/voices/from", json!(from), "an https address"))) {
            let mut given = given.clone();
            *given.pointer_mut(at).unwrap() = value.clone();
            let feature = Feature::read(&given);
            assert!(feature.works() && feature.troubles.iter().any(|trouble| trouble.contains(why)), "{at} {value}: {:?}", feature.troubles);
        }
    }

    #[test]
    fn a_wish_this_mint_does_not_know_is_still_shown_before_somebody_agrees() {
        let feature = Feature::read(&json!({"contract": 7, "hears": ["unliked", "downloaded"], "pages": [{"id": "a", "name": "A", "for": "admins"}]}));
        assert!(!feature.works());
        assert_eq!(feature.asks(), ["data", "hears:downloaded", "hears:liked", "shows:admin"]);
        let said = sentences(&feature.asks());
        assert_eq!(said[2], "Wants something this Mint doesn’t know yet: hears:downloaded.");
        assert_eq!(new_asks(&["data".into(), "hears:liked".into()], &feature.asks()), ["hears:downloaded", "shows:admin"]);
        assert!(sentences(&[]).is_empty());
    }

    #[test]
    fn every_value_is_checked_against_its_field() {
        let field = |given: Value| Field::read(&given, "value").unwrap();
        let base = |kind: &str, more: Value| {
            let mut given = json!({"id": "x", "label": "X", "kind": kind});
            given.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            field(given)
        };
        let check = |field: &Field, good: &[(Value, Value)], bad: &[Value]| {
            for (given, kept) in good {
                assert_eq!(field.check(given).as_ref(), Ok(kept), "{given}");
            }
            for given in bad {
                assert!(field.check(given).is_err(), "{given}");
            }
        };
        check(&base("switch", json!({})), &[(json!(true), json!(true))], &[json!("true"), json!(1), json!(null)]);
        let options = json!({"options": [{"value": "a", "label": "A"}, {"value": "b", "label": "B"}]});
        check(&base("choice", options), &[(json!("b"), json!("b"))], &[json!("c"), json!(0)]);
        let name = base("text", json!({"max": 4, "needed": true}));
        check(&name, &[(json!(" Ada "), json!("Ada")), (json!("🌱🌱🌱🌱"), json!("🌱🌱🌱🌱"))], &[json!("Grace"), json!("  "), json!("a\nb"), json!("\u{202e}a"), json!("\u{7}")]);
        assert_eq!(name.check(&json!("")).unwrap_err(), "This is needed.");
        check(&base("text", json!({"long": true})), &[(json!("a\r\nb\tc"), json!("a\nb\tc")), (json!(""), json!(""))], &[json!("a\u{0}")]);
        let slider = base("slider", json!({"min": 0, "max": 1, "step": 0.1}));
        check(&slider, &[(json!(0.30000000000000004), json!(0.3)), (json!(1), json!(1)), (json!(0.04), json!(0))], &[json!(1.1), json!(-0.1), json!("1")]);
        check(&base("number", json!({"min": -5, "max": 5})), &[(json!(2.5), json!(2.5)), (json!(3.0), json!(3))], &[json!(6)]);
        check(&base("time", json!({})), &[(json!("07:30"), json!("07:30"))], &[json!("7:30"), json!("24:00"), json!("07:60"), json!("+7:30")]);
        check(&base("secret", json!({})), &[(json!("chlorophyll"), json!("chlorophyll"))], &[json!("a\nb"), json!("x".repeat(501))]);

        let secret = base("secret", json!({"value": "leaked", "saved": false}));
        assert!(secret.value.is_null());
        assert_eq!(secret.show(&json!("chlorophyll")), json!({"id": "x", "label": "X", "kind": "secret", "saved": true}));
        assert_eq!(slider.show(&json!(0.3)), json!({"id": "x", "label": "X", "kind": "slider", "min": 0, "max": 1, "step": 0.1, "value": 0.3}));
        assert!(Field::read(&json!({"id": "x", "label": "X", "kind": "text", "value": "", "needed": true}), "value").is_ok(), "a form begins empty");
    }
}
