use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// The version of the shared part.
pub const LINK: u32 = 1;
/// How a plugin says in `does` (in Lavender `resources`) that it takes part.
pub const DOES: &str = "link";
/// Where every app says that it belongs to the family, for anybody who asks.
pub const WELL_KNOWN: &str = "/.well-known/apothecary.json";

pub const MAX_TITLE: usize = 200;
pub const MAX_TEXT: usize = 4_000;
/// All of an event's `data`. If there is more, its largest values are left out.
pub const MAX_DATA: usize = 32 * 1024;
pub const MAX_PEOPLE: usize = 50;
/// Upper bound for one question or answer.
pub const MAX_BODY: usize = 512 * 1024;
/// Upper bound for what an act answers.
pub const MAX_ANSWER: usize = 128 * 1024;

/// What [`WELL_KNOWN`] answers. It names no version of the app: anybody can read it.
pub fn well_known(id: &str, name: &str) -> Value {
    json!({ "apothecary": 1, "app": id, "name": name, "link": LINK })
}

// ----- what a plugin asks for -------------------------------------------------------------------

/// `link` in `plugin.json` and `manifest.json`. What counts is the signed file that somebody agreed to.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Asks {
    pub version: u32,
    /// Events it wants to hear: `incident.opened`, `incident.*` or `*`.
    pub hears: Vec<String>,
    /// What it wants to do, written the same way.
    pub acts: Vec<String>,
}

fn fits(pattern: &str, id: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some("") => true,
        Some(start) => start.ends_with('.') && id.starts_with(start),
        None => pattern == id,
    }
}

/// `incident.opened`: small letters, digits, `-` and `_` between dots.
pub fn is_id(id: &str) -> bool {
    let part = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_'));
    id.len() <= 80 && id.split('.').all(part)
}

impl Asks {
    pub fn hears(&self, event: &str) -> bool {
        self.hears.iter().any(|pattern| fits(pattern, event))
    }

    pub fn may(&self, act: &str) -> bool {
        self.acts.iter().any(|pattern| fits(pattern, act))
    }

    /// Whether this can be in a plugin's file, for whoever builds a source.
    pub fn check(&self) -> Result<(), String> {
        if self.version != LINK {
            return Err(format!("\"link\" needs \"version\": {LINK}"));
        }
        if self.hears.is_empty() && self.acts.is_empty() {
            return Err("\"link\" asks for nothing: name something in \"hears\" or \"acts\"".into());
        }
        if self.hears.len() > 60 || self.acts.len() > 60 {
            return Err("\"link\" names more than 60 things: use \"*\" or \"kind.*\"".into());
        }
        let good = |name: &String| name == "*" || is_id(name.strip_suffix(".*").unwrap_or(name));
        match self.hears.iter().chain(&self.acts).find(|name| !good(name)) {
            Some(name) => Err(format!("{name:?} in \"link\" is no name of an event or act")),
            None => Ok(()),
        }
    }

    /// What this asks for and `before` didn't. An update that brings any of it needs somebody's yes.
    pub fn beyond(&self, before: &Self) -> Vec<String> {
        // `x.*` is within `*` and within `x.*`, but not within `x.y`.
        let within = |name: &str, all: &[String]| all.iter().any(|pattern| pattern == name || pattern == "*" || (!name.ends_with('*') && fits(pattern, name)) || pattern.strip_suffix('*').is_some_and(|start| start.ends_with('.') && name.starts_with(start)));
        let hears = self.hears.iter().filter(|name| !within(name, &before.hears)).map(|name| format!("hears:{name}"));
        let acts = self.acts.iter().filter(|name| !within(name, &before.acts)).map(|name| format!("acts:{name}"));
        hears.chain(acts).collect()
    }

    /// What people read before they say yes. `app` is the app's name, such as `Nettle`. That includes what this app
    /// doesn't know: a newer one may have it, and nobody is asked again then.
    pub fn sentences(&self, app: &str, offers: &Offers) -> Vec<String> {
        let (mut all, mut unknown) = (Vec::new(), Vec::new());
        if self.hears.iter().any(|name| name == "*") {
            all.push(format!("Hears everything that {app} tells plugins, with names and email addresses."));
        } else if !self.hears.is_empty() {
            let names: Vec<_> = offers.events.iter().filter(|event| self.hears(&event.id)).map(|event| low(&event.name)).collect();
            if !names.is_empty() {
                unknown.extend(self.hears.iter().filter(|name| !offers.events.iter().any(|event| fits(name, &event.id))).cloned());
            }
            all.push(format!("Hears when: {}. With names and email addresses.", list(&names, &self.hears)));
        }
        if self.acts.iter().any(|name| name == "*") {
            all.push(format!("Does everything that {app} lets plugins do, also in the name of members and with their rights."));
        } else if !self.acts.is_empty() {
            let acts: Vec<_> = offers.acts.iter().filter(|act| self.may(&act.id)).collect();
            let names: Vec<_> = acts.iter().map(|act| low(&act.name)).collect();
            let who = if acts.iter().any(|act| act.who != Who::App) { ", also in the name of members and with their rights" } else { "" };
            if !names.is_empty() {
                unknown.extend(self.acts.iter().filter(|name| !offers.acts.iter().any(|act| fits(name, &act.id))).cloned());
            }
            all.push(format!("Can: {}{who}.", list(&names, &self.acts)));
        }
        if !unknown.is_empty() {
            all.push(format!("Asks for what this {app} doesn't know: {}. A newer one may give it.", unknown.join(", ")));
        }
        all
    }
}

fn low(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().map(|first| first.to_lowercase().chain(letters).collect()).unwrap_or_default()
}

fn list(names: &[String], asked: &[String]) -> String {
    if names.is_empty() { asked.join(", ") } else { names.join(", ") }
}

// ----- what an app offers -----------------------------------------------------------------------

/// Everything that can happen in an app and be done in it, as far as plugins are concerned.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Offers {
    pub events: Vec<Happening>,
    pub acts: Vec<Act>,
}

impl Offers {
    pub fn act(&self, id: &str) -> Option<&Act> {
        self.acts.iter().find(|act| act.id == id)
    }

    /// Only what a plugin asked for.
    pub fn within(&self, asks: &Asks) -> Self {
        Self {
            events: self.events.iter().filter(|event| asks.hears(&event.id)).cloned().collect(),
            acts: self.acts.iter().filter(|act| asks.may(&act.id)).cloned().collect(),
        }
    }

    /// For a test in every app: names are well formed and there once, and fields only lead to lists that exist.
    pub fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for (id, name) in self.events.iter().map(|event| (&event.id, &event.name)).chain(self.acts.iter().map(|act| (&act.id, &act.name))) {
            if !is_id(id) || name.trim().is_empty() || name.chars().count() > 80 {
                return Err(format!("{id:?} needs a well formed id and a name of at most 80 letters"));
            }
        }
        for id in self.events.iter().map(|event| format!("event {}", event.id)).chain(self.acts.iter().map(|act| format!("act {}", act.id))) {
            if !seen.insert(id.clone()) {
                return Err(format!("{id} is there twice"));
            }
        }
        for act in &self.acts {
            for field in &act.fields {
                if !is_id(&field.id) || field.label.trim().is_empty() {
                    return Err(format!("{}: {:?} needs a well formed id and a label", act.id, field.id));
                }
                if field.from.as_ref().is_some_and(|from| !self.act(from).is_some_and(|act| act.reads)) {
                    return Err(format!("{}: {:?} takes its choices from an act that isn't there or doesn't only read", act.id, field.id));
                }
                if field.kind == FieldKind::Choice && field.options.is_empty() && field.from.is_none() {
                    return Err(format!("{}: {:?} has nothing to choose from", act.id, field.id));
                }
            }
        }
        Ok(())
    }
}

/// Something that can happen.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Happening {
    pub id: String,
    /// As a short sentence: `An incident opened`.
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// What is in `data`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<Given>,
}

/// A value that an event or the outcome of an act has.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Given {
    pub id: String,
    pub label: String,
}

impl Happening {
    pub fn new(id: &str, name: &str) -> Self {
        Self { id: id.into(), name: name.into(), ..Self::default() }
    }

    pub fn about(mut self, about: &str) -> Self {
        self.about = about.into();
        self
    }

    pub fn with(mut self, id: &str, label: &str) -> Self {
        self.data.push(Given { id: id.into(), label: label.into() });
        self
    }
}

/// In whose name something is done.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    /// The app itself. Nobody's rights are used.
    #[default]
    App,
    /// Either of the two.
    Either,
    /// Always one member, with exactly the rights of that member: `for` has to say who. Also what only a newer app knows.
    #[serde(other)]
    Person,
}

/// Something that can be done.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Act {
    pub id: String,
    /// As an order: `Write a message in a channel`.
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    pub who: Who,
    /// It changes nothing. One that lists things answers `{"items":[{"id","title","text"?,"link"?}]}`.
    pub reads: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gives: Vec<Given>,
}

impl Act {
    /// Something the app does in its own name.
    pub fn new(id: &str, name: &str) -> Self {
        Self { id: id.into(), name: name.into(), ..Self::default() }
    }

    pub fn about(mut self, about: &str) -> Self {
        self.about = about.into();
        self
    }

    pub fn for_person(mut self) -> Self {
        self.who = Who::Person;
        self
    }

    pub fn for_either(mut self) -> Self {
        self.who = Who::Either;
        self
    }

    pub fn reads(mut self) -> Self {
        self.reads = true;
        self
    }

    pub fn field(mut self, field: Field) -> Self {
        self.fields.push(field);
        self
    }

    pub fn gives(mut self, id: &str, label: &str) -> Self {
        self.gives.push(Given { id: id.into(), label: label.into() });
        self
    }

    /// Looks at what came with a call: everything is there and of its kind. What nobody named is left out.
    pub fn read(&self, input: &Value) -> Result<Map<String, Value>, Refusal> {
        let none = Map::new();
        let input = match input {
            Value::Object(input) => input,
            Value::Null => &none,
            _ => return Err(Refusal::wrong("The input has to be an object")),
        };
        let mut read = Map::new();
        for field in &self.fields {
            let value = input.get(&field.id).filter(|value| !value.is_null() && value.as_str() != Some("")).cloned();
            match value.or_else(|| field.default.clone()) {
                Some(value) => drop(read.insert(field.id.clone(), field.read(value)?)),
                None if field.optional => {}
                None => return Err(Refusal::wrong(format!("“{}” is missing", field.label))),
            }
        }
        Ok(read)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    /// Several lines, in Markdown.
    Long,
    Number,
    Switch,
    /// One of `options`, or an `id` of what the act in `from` lists.
    Choice,
    /// A moment in RFC 3339: `2026-12-30T09:00:00+01:00`.
    Time,
    /// `YYYY-MM-DD`
    Date,
    /// An address on the web: `https://…`, or `http://…` for an app that has no public one.
    Link,
    /// A [`Person`]. An email address alone is taken too.
    Person,
    /// Up to 50 of them.
    People,
    /// One line.
    #[default]
    Text,
    /// One that only a newer app has. Until then it is a text.
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub kind: FieldKind,
    pub optional: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub help: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    /// An act of this app that lists what can be chosen: `channel.list`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

impl Field {
    pub fn new(kind: FieldKind, id: &str, label: &str) -> Self {
        Self { id: id.into(), label: label.into(), kind, ..Self::default() }
    }

    pub fn text(id: &str, label: &str) -> Self {
        Self::new(FieldKind::Text, id, label)
    }

    pub fn long(id: &str, label: &str) -> Self {
        Self::new(FieldKind::Long, id, label)
    }

    /// Chosen among what an act of the same app lists.
    pub fn from(id: &str, label: &str, act: &str) -> Self {
        Self { from: Some(act.into()), ..Self::new(FieldKind::Choice, id, label) }
    }

    pub fn choice(id: &str, label: &str, options: &[(&str, &str)]) -> Self {
        let options = options.iter().map(|(value, label)| Choice { value: (*value).into(), label: (*label).into() }).collect();
        Self { options, ..Self::new(FieldKind::Choice, id, label) }
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    pub fn help(mut self, help: &str) -> Self {
        self.help = help.into();
        self
    }

    pub fn usually(mut self, value: impl Into<Value>) -> Self {
        self.default = Some(value.into());
        self
    }

    fn read(&self, value: Value) -> Result<Value, Refusal> {
        let wrong = |what: &str| Err(Refusal::wrong(format!("“{}” has to be {what}", self.label)));
        let line = |value: &Value| match value {
            Value::String(text) => Some(text.trim().to_owned()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        };
        match self.kind {
            FieldKind::Text | FieldKind::Other => match line(&value) {
                Some(text) if text.chars().count() <= 2_000 => Ok(text.replace(['\r', '\n'], " ").into()),
                Some(_) => wrong("at most 2,000 letters long"),
                None => wrong("a text"),
            },
            FieldKind::Long => match line(&value) {
                Some(text) if text.chars().count() <= 200_000 => Ok(text.into()),
                Some(_) => wrong("at most 200,000 letters long"),
                None => wrong("a text"),
            },
            FieldKind::Number => match &value {
                Value::Number(_) => Ok(value),
                Value::String(text) => match (text.trim().parse::<i64>(), text.trim().parse::<f64>()) {
                    (Ok(number), _) => Ok(number.into()),
                    (_, Ok(number)) if number.is_finite() => Ok(number.into()),
                    _ => wrong("a number"),
                },
                _ => wrong("a number"),
            },
            FieldKind::Switch => match (value.as_bool(), value.as_str()) {
                (Some(on), _) => Ok(on.into()),
                (_, Some("true")) => Ok(true.into()),
                (_, Some("false")) => Ok(false.into()),
                _ => wrong("true or false"),
            },
            FieldKind::Choice => match line(&value) {
                Some(text) if self.from.is_some() || self.options.iter().any(|option| option.value == text) => Ok(text.into()),
                _ => wrong("one of the choices"),
            },
            FieldKind::Time => match value.as_str() {
                Some(text) if is_moment(text.trim()) => Ok(text.trim().into()),
                _ => wrong("a moment, such as 2026-12-30T09:00:00Z"),
            },
            FieldKind::Date => match value.as_str() {
                Some(text) if is_date(text.trim()) => Ok(text.trim().into()),
                _ => wrong("a day, such as 2026-12-30"),
            },
            FieldKind::Link => match value.as_str() {
                Some(text) if is_address(text.trim()) => Ok(text.trim().into()),
                _ => wrong("an address that begins with https:// or http://"),
            },
            FieldKind::Person => match Person::read(&value) {
                Some(person) => Ok(json!(person)),
                None => wrong("a person, by email address"),
            },
            FieldKind::People => {
                let all = match &value {
                    Value::Array(all) => all.iter().map(Person::read).collect::<Option<Vec<_>>>(),
                    Value::String(text) => text.split([',', ';']).filter(|part| !part.trim().is_empty()).map(|part| Person::read(&part.trim().into())).collect(),
                    one => Person::read(one).map(|person| vec![person]),
                };
                match all {
                    Some(all) if all.len() <= MAX_PEOPLE => Ok(json!(all)),
                    _ => wrong("at most 50 people, by email address"),
                }
            }
        }
    }
}

/// Nothing else that a browser would follow, such as `javascript:`.
fn is_address(text: &str) -> bool {
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"));
    text.len() <= 2_000 && rest.is_some_and(|rest| !rest.is_empty()) && !text.contains(|letter: char| letter.is_whitespace() || letter.is_control())
}

fn digits(text: &str, count: usize) -> bool {
    text.len() == count && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_date(text: &str) -> bool {
    let parts: Vec<_> = text.split('-').collect();
    matches!(parts[..], [year, month, day] if digits(year, 4) && digits(month, 2) && digits(day, 2) && ("01"..="12").contains(&month) && ("01"..="31").contains(&day))
}

/// Good enough to keep nonsense out; the app parses it with its own clock.
fn is_moment(text: &str) -> bool {
    let Some((date, time)) = text.split_once('T') else { return false };
    let zone = time.ends_with('Z') || time.rfind(['+', '-']).is_some_and(|at| at >= 5);
    is_date(date) && zone && time.is_ascii() && digits(time.get(..2).unwrap_or(""), 2) && time.get(2..3) == Some(":") && digits(time.get(3..5).unwrap_or(""), 2)
}

// ----- people -----------------------------------------------------------------------------------

/// Somebody, as all apps know them. `sub` is who they are at Stem and wins over the address.
///
/// **An app may find a member by `email` only if it knows that the address is theirs**: it was confirmed, or an
/// administrator wrote it down. Otherwise anybody could sign up with somebody else's and get what is meant for them.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Person {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Person {
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Self {
        Self { sub: None, email: Some(email.into()), name: Some(name.into()) }
    }

    /// With who they are at Stem, if this account is connected with it.
    pub fn at_stem(mut self, sub: Option<String>) -> Self {
        self.sub = sub;
        self
    }

    /// `"ada@example.org"` or `{"sub"?, "email"?, "name"?}`. None if that says nobody.
    pub fn read(value: &Value) -> Option<Self> {
        let person = match value {
            Value::String(email) => Self { email: Some(email.clone()), ..Self::default() },
            value => serde_json::from_value(value.clone()).ok()?,
        };
        let tidy = |text: Option<String>, most: usize| text.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty() && text.len() <= most && !text.contains(char::is_control));
        let person = Self { sub: tidy(person.sub, 200), email: tidy(person.email, 320).filter(|email| is_email(email)), name: tidy(person.name, 200) };
        (person.sub.is_some() || person.email.is_some()).then_some(person)
    }
}

fn is_email(text: &str) -> bool {
    text.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.') && !host.contains('@') && !text.contains([' ', '<', '>', ',', ';']))
}

// ----- events and calls -------------------------------------------------------------------------

/// What an event is about.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Item {
    pub kind: String,
    pub id: String,
}

/// Something happened. `title`, `text` and `link` make sense without knowing the app.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Event {
    /// The same one can arrive twice, with the same id.
    pub id: String,
    pub event: String,
    /// Unix milliseconds.
    pub at: i64,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Where in the app it can be seen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Who did it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<Person>,
    /// Whom it concerns.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<Item>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub data: Map<String, Value>,
    /// The id of the call that made it happen, if a plugin did. So nothing goes round in circles.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

impl Event {
    pub fn new(event: &str, title: impl Into<String>) -> Self {
        Self { event: event.into(), title: title.into(), ..Self::default() }
    }

    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    pub fn link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }

    pub fn by(mut self, person: Person) -> Self {
        self.by = Some(person);
        self
    }

    pub fn people(mut self, people: Vec<Person>) -> Self {
        self.people = people;
        self
    }

    pub fn item(mut self, kind: &str, id: impl ToString) -> Self {
        self.item = Some(Item { kind: kind.into(), id: id.to_string() });
        self
    }

    pub fn data(mut self, id: &str, value: impl Into<Value>) -> Self {
        self.data.insert(id.into(), value.into());
        self
    }

    /// Unix milliseconds. Left out, it is now.
    pub fn at(mut self, at: i64) -> Self {
        self.at = at;
        self
    }

    pub(crate) fn tidy(mut self) -> Self {
        self.title = short(self.title.replace(['\r', '\n'], " ").trim(), MAX_TITLE);
        self.text = short(self.text.trim(), MAX_TEXT);
        self.people.truncate(MAX_PEOPLE);
        let size = |value: &Value| serde_json::to_vec(value).map_or(usize::MAX, |value| value.len());
        let mut sizes: Vec<_> = self.data.iter().map(|(id, value)| (size(value).saturating_add(id.len() + 4), id.clone())).collect();
        let mut all = sizes.iter().fold(0usize, |all, (size, _)| all.saturating_add(*size));
        if all > MAX_DATA {
            sizes.sort();
            while let Some((size, id)) = (all > MAX_DATA).then(|| sizes.pop()).flatten() {
                self.data.remove(&id);
                all = all.saturating_sub(size);
            }
            self.data.insert("cut".into(), true.into());
        }
        self
    }
}

pub(crate) fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text.into(),
        Some(_) => text.chars().take(most - 1).chain(['…']).collect(),
    }
}

/// A plugin wants something done.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Call {
    /// Its place in the plugin's row, from 1.
    pub n: u64,
    /// The same id is the same work: it is done once.
    pub id: String,
    pub act: String,
    pub input: Value,
    /// In whose name.
    #[serde(rename = "for", skip_serializing_if = "Option::is_none")]
    pub person: Option<Person>,
    /// The id of the plugin that asks. The app's side fills it in; the plugin doesn't say it.
    #[serde(skip)]
    pub plugin: String,
    /// What people call it, for sentences such as `Ada through Vine`.
    #[serde(skip)]
    pub plugin_name: String,
}

impl Call {
    /// Reads one call as a plugin gave it out. An error is for the plugin: it is told that the call ended with it.
    pub(crate) fn read(call: &Value) -> Result<Self, Refusal> {
        let person = match &call["for"] {
            Value::Null => None,
            // Never as if nobody was named: an act for either would be done with the rights of the app.
            person => Some(Person::read(person).ok_or_else(|| Refusal::new(Code::Nobody, "“for” names nobody: it needs a “sub” or an “email”"))?),
        };
        let act = call["act"].as_str().ok_or_else(|| Refusal::wrong("The call doesn’t say which “act” it asks for"))?;
        Ok(Self {
            n: call["n"].as_u64().unwrap_or_default(),
            id: call["id"].as_str().unwrap_or_default().into(),
            act: act.into(),
            input: call["input"].clone(),
            person,
            ..Self::default()
        })
    }

    /// The whole input as a type of the app's own.
    pub fn to<T: serde::de::DeserializeOwned>(&self) -> Result<T, Refusal> {
        serde_json::from_value(self.input.clone()).map_err(|error| Refusal::wrong(format!("The input makes no sense: {error}")))
    }

    pub fn text(&self, id: &str) -> Option<&str> {
        self.input.get(id).and_then(Value::as_str)
    }

    pub fn number(&self, id: &str) -> Option<f64> {
        self.input.get(id).and_then(Value::as_f64)
    }

    pub fn on(&self, id: &str) -> bool {
        self.input.get(id).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn people(&self, id: &str) -> Vec<Person> {
        match self.input.get(id) {
            Some(Value::Array(all)) => all.iter().filter_map(Person::read).collect(),
            Some(one) => Person::read(one).into_iter().collect(),
            None => Vec::new(),
        }
    }
}

/// How a call ended.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Done {
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub output: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<Code>,
    /// A sentence for people.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The plugin never asked for this when it was installed.
    NotAsked,
    /// There is no such act or thing, or this person can't see it.
    Missing,
    /// The input is wrong.
    Wrong,
    /// Nobody here is that person.
    Nobody,
    /// This person, or this app as it is set up, doesn't allow it.
    Refused,
    /// Not now. The same can work later, with a new id.
    Later,
    /// The app stopped in the middle, so nobody knows whether it was done. Not to be repeated blindly.
    Unsure,
    /// The app made a mistake. Also a reason that only a newer app has.
    #[serde(other)]
    Broken,
}

/// Why something isn't done, with a sentence for people.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub code: Code,
    pub error: String,
}

impl Refusal {
    pub fn new(code: Code, error: impl Into<String>) -> Self {
        Self { code, error: error.into() }
    }

    pub fn wrong(error: impl Into<String>) -> Self {
        Self::new(Code::Wrong, error)
    }

    pub fn missing(error: impl Into<String>) -> Self {
        Self::new(Code::Missing, error)
    }

    pub fn nobody() -> Self {
        Self::new(Code::Nobody, "Nobody here has this address, or it was never confirmed")
    }

    pub fn refused(error: impl Into<String>) -> Self {
        Self::new(Code::Refused, error)
    }

    pub fn later(error: impl Into<String>) -> Self {
        Self::new(Code::Later, error)
    }

    pub fn broken(error: impl Into<String>) -> Self {
        Self::new(Code::Broken, error)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

impl std::error::Error for Refusal {}

// ----- the four questions -----------------------------------------------------------------------

/// Who is talking.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct App {
    /// `nettle`
    pub id: String,
    /// `Nettle`
    pub name: String,
    pub version: String,
    /// Where people open it: `https://nettle.example.org`, no slash at the end. Empty if nobody said.
    pub address: String,
}

/// `POST link/hello`
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Hello {
    pub link: u32,
    pub app: App,
    #[serde(flatten)]
    pub offers: Offers,
}

/// What a plugin answers to it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Welcome {
    pub link: u32,
    /// Another one after every start of the plugin.
    pub epoch: String,
}

/// `POST link/events`
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Events {
    pub events: Vec<Event>,
}

/// `POST link/calls`: held until there is something newer than `after`, or for `wait` seconds.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Ask {
    pub epoch: String,
    pub after: u64,
    pub wait: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Calls {
    /// If it isn't the one that was asked for, the app says hello again.
    pub epoch: String,
    pub calls: Vec<Call>,
}

/// `POST link/done`
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Outcomes {
    pub done: Vec<Done>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(hears: &[&str], acts: &[&str]) -> Asks {
        let all = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        Asks { version: 1, hears: all(hears), acts: all(acts) }
    }

    #[test]
    fn a_star_stands_for_whole_words() {
        let some = asks(&["incident.*", "monitor.down"], &["*"]);
        assert!(some.hears("incident.opened") && some.hears("monitor.down"));
        assert!(!some.hears("incidental.opened") && !some.hears("incident") && !some.hears("monitor.up"));
        assert!(some.may("anything.at-all"));
        assert!(!asks(&[], &["note*"]).may("note.add"), "a star after half a word means nothing");
    }

    #[test]
    fn an_update_that_wants_more_is_noticed() {
        let before = asks(&["incident.*"], &["note.add"]);
        assert!(asks(&["incident.opened"], &["note.add"]).beyond(&before).is_empty());
        assert!(asks(&["incident.*"], &[]).beyond(&before).is_empty());
        assert_eq!(asks(&["*"], &["note.*"]).beyond(&before), ["hears:*", "acts:note.*"]);
        assert!(asks(&["a.*", "b"], &["c"]).beyond(&asks(&["*"], &["*"])).is_empty());
        assert_eq!(asks(&["incident.*"], &[]).beyond(&asks(&["incident.opened"], &[])), ["hears:incident.*"]);
    }

    #[test]
    fn nonsense_is_refused_before_it_is_signed() {
        assert!(asks(&["*"], &[]).check().is_ok());
        assert!(asks(&["incident.*"], &["note.add"]).check().is_ok());
        for bad in [asks(&[], &[]), asks(&["Incident"], &[]), asks(&["a b"], &[]), asks(&[".x"], &[]), asks(&["x*"], &[]), Asks { version: 2, ..asks(&["*"], &[]) }] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn input_is_read_by_its_fields() {
        let act = Act::new("event.create", "Make an event")
            .field(Field::text("title", "Title"))
            .field(Field::new(FieldKind::Time, "start", "Start"))
            .field(Field::new(FieldKind::Number, "minutes", "Minutes").usually(30))
            .field(Field::new(FieldKind::People, "guests", "Guests").optional())
            .field(Field::choice("kind", "Kind", &[("busy", "Busy"), ("free", "Free")]).optional())
            .field(Field::new(FieldKind::Link, "url", "Link").optional());
        for (link, good) in [("https://sage.example.org/e/1", true), ("http://localhost:8390/e/1", true), ("javascript:alert(1)", false), ("https://", false), ("https://a b", false), ("sage.example.org", false)] {
            assert_eq!(act.read(&json!({ "title": "x", "start": "2026-12-30T09:00:00Z", "url": link })).is_ok(), good, "{link}");
        }
        let read = act.read(&json!({ "title": " Tea\nparty ", "start": "2026-12-30T09:00:00+01:00", "guests": "ada@example.org, bo@example.org", "extra": 1 })).unwrap();
        assert_eq!(read["title"], "Tea party");
        assert_eq!(read["minutes"], 30);
        assert_eq!(read["guests"], json!([{ "email": "ada@example.org" }, { "email": "bo@example.org" }]));
        assert!(!read.contains_key("extra"));
        for bad in [
            json!({ "start": "2026-12-30T09:00:00Z" }),
            json!({ "title": "x", "start": "tomorrow" }),
            json!({ "title": "x", "start": "2026-13-30T09:00:00Z" }),
            json!({ "title": "x", "start": "2026-12-30T09:00:00" }),
            json!({ "title": "x", "start": "2026-12-30T09:00:00Z", "minutes": "many" }),
            json!({ "title": "x", "start": "2026-12-30T09:00:00Z", "kind": "gone" }),
            json!({ "title": "x", "start": "2026-12-30T09:00:00Z", "guests": ["nobody"] }),
            json!({ "title": { "a": 1 }, "start": "2026-12-30T09:00:00Z" }),
            json!([]),
        ] {
            assert_eq!(act.read(&bad).unwrap_err().code, Code::Wrong, "{bad}");
        }
    }

    #[test]
    fn people_have_an_address_or_a_sub() {
        assert_eq!(Person::read(&json!("ada@example.org")).unwrap().email.unwrap(), "ada@example.org");
        assert!(Person::read(&json!({ "sub": "u1" })).is_some());
        for nobody in [json!({ "name": "Ada" }), json!("ada"), json!("a@b"), json!("a b@example.org"), json!("x@y.z,q@y.z"), json!(3)] {
            assert!(Person::read(&nobody).is_none(), "{nobody}");
        }
    }

    #[test]
    fn long_things_are_cut() {
        let event = Event::new("x", "a\nb".repeat(200)).text("é".repeat(5_000)).data("big", "x".repeat(MAX_DATA)).tidy();
        assert_eq!(event.title.chars().count(), MAX_TITLE);
        assert_eq!(event.text.chars().count(), MAX_TEXT);
        assert_eq!(event.data.get("cut"), Some(&json!(true)));
        let event = Event::new("x", "a").data("id", "7").data("big", "x".repeat(MAX_DATA)).data("half", "x".repeat(MAX_DATA / 2)).tidy();
        assert!(event.data.len() == 3 && ["cut", "half", "id"].iter().all(|id| event.data.contains_key(*id)), "only the largest is left out");
        let event = Event::new("x", "a").data("id", "7").tidy();
        assert_eq!(event.data.len(), 1);
    }

    /// Apps and Vine are updated one after another, so each has to get along with what only the other knows.
    #[test]
    fn what_is_newer_can_still_be_read() {
        let act: Act = serde_json::from_value(json!({ "id": "file.add", "name": "Add a file", "who": "robot", "colour": "red", "fields": [{ "id": "file", "label": "File", "kind": "file" }] })).unwrap();
        assert_eq!((act.who, act.fields[0].kind), (Who::Person, FieldKind::Other), "the careful one, and what everybody can fill in");
        assert_eq!(act.fields[0].read(json!("a.txt")).unwrap(), json!("a.txt"));
        let outcomes: Outcomes = serde_json::from_value(json!({ "done": [{ "id": "a", "ok": false, "code": "too_many" }, { "id": "b", "ok": true }] })).unwrap();
        assert_eq!((outcomes.done[0].code, outcomes.done.len()), (Some(Code::Broken), 2));
        for name in ["app", "person", "either"] {
            assert_eq!(json!(serde_json::from_value::<Who>(json!(name)).unwrap()), json!(name));
        }
    }

    #[test]
    fn letters_are_counted_and_not_bytes() {
        let act = Act::new("page.create", "Make a page").field(Field::long("text", "Text"));
        assert!(act.read(&json!({ "text": "ж".repeat(200_000) })).is_ok());
        assert!(act.read(&json!({ "text": "ж".repeat(200_001) })).is_err());
    }
}
