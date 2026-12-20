//! The one description of a station that the admin builder and an AI agent both send.
//!
//! Nothing is guessed or silently dropped: every problem is reported with the JSON path it was
//! found at, so an agent can correct its own answer.
use super::browser_catalog_search::safe_thumbnail_url;
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub(super) const MAX_STATIONS: usize = 20;
pub(super) const MAX_TRACKS: usize = 200;
pub(super) const MAX_TITLE: usize = 80;
pub(super) const MAX_SUBTITLE: usize = 120;
pub(super) const MAX_DESCRIPTION: usize = 500;
pub(super) const MAX_CATEGORY: usize = 60;
pub(super) const MAX_COVER_TITLE: usize = 40;
pub(super) const MAX_COVER_CAPTION: usize = 20;
const MAX_SONG_TEXT: usize = 200;
const MAX_ERRORS: usize = 50;
pub(super) const MIN_CONTRAST: f64 = 3.0;
pub(super) const PATTERNS: [&str; 36] = [
    "rings", "diamond", "waves", "sunburst", "stripes", "bars", "orbit", "dots", "arches",
    "grid", "sunset", "moon", "stars", "mountains", "skyline", "palms", "zigzag", "checker",
    "scales", "hexagons", "triangles", "tunnel", "spiral", "vinyl", "waveform", "cassette", "disco",
    "flower", "leaves", "hearts", "bolt", "confetti", "clouds", "blobs", "ripples", "weave",
];
/// Paper, ink and accent used when a station arrives without a cover.
const PALETTES: [[&str; 3]; 8] = [
    ["#c2ed78", "#183921", "#8fd14f"],
    ["#bdb0ed", "#291b4a", "#8d7be0"],
    ["#f1a793", "#471c2a", "#e0705a"],
    ["#293575", "#fff1df", "#5566c9"],
    ["#e8c35f", "#3b2816", "#d9902f"],
    ["#9ec6e7", "#152c47", "#5b9bd5"],
    ["#ff5d8f", "#2a0a1c", "#ffb03a"],
    ["#1b1b3a", "#f7f3ff", "#b14aed"],
];

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Problem {
    pub(super) path: String,
    pub(super) message: String,
}

impl Problem {
    pub(super) fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
    pub(super) fn view(&self) -> Value {
        json!({"path": self.path, "message": self.message})
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Spec {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) description: String,
    pub(super) category: String,
    pub(super) published: Option<bool>,
    pub(super) cover: Value,
    pub(super) tracks: Vec<(String, String)>,
}

/// Lowercase words joined by single dashes; `None` when a title has no usable letters.
pub(super) fn slug(title: &str) -> Option<String> {
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::new();
    for c in title.nfkd().filter(|c| c.is_ascii()) {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') && c != '\'' {
            out.push('-');
        }
    }
    out.truncate(64);
    let out = out.trim_matches('-').to_owned();
    (!out.is_empty()).then_some(out)
}

pub(super) fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn hex(value: &str) -> Option<[f64; 3]> {
    let digits = value.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| {
        let v = f64::from(u8::from_str_radix(&digits[at..at + 2], 16).unwrap_or(0)) / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    Some([channel(0), channel(2), channel(4)])
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let light = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub(super) fn default_cover(title: &str, kind: &str) -> Value {
    let seed = title.bytes().fold(7usize, |n, b| n.wrapping_mul(31).wrapping_add(usize::from(b)));
    let [paper, ink, accent] = PALETTES[seed % PALETTES.len()];
    let words: String = title.chars().take(MAX_COVER_TITLE).collect();
    json!({
        "title": words.trim().replacen(' ', "\n", 1), "caption": if kind == "mixtape" { "Mixtape" } else { "Station" },
        "paper": paper, "ink": ink, "accent": accent,
        "pattern": PATTERNS[(seed / PALETTES.len()) % PATTERNS.len()], "photo": Value::Null,
    })
}

pub(super) struct Reader {
    pub(super) problems: Vec<Problem>,
}

impl Reader {
    pub(super) fn add(&mut self, path: &str, message: impl Into<String>) {
        if self.problems.len() < MAX_ERRORS {
            self.problems.push(Problem::new(path, message));
        }
    }

    pub(super) fn object<'a>(&mut self, value: &'a Value, path: &str, allowed: &[&str]) -> Option<&'a Map<String, Value>> {
        let Some(object) = value.as_object() else {
            self.add(path, "must be an object.");
            return None;
        };
        for key in object.keys().filter(|key| !allowed.contains(&key.as_str())) {
            let name: String = key.chars().take(60).collect();
            self.add(&format!("{path}.{name}"), format!("is not a known field. Use only: {}.", allowed.join(", ")));
        }
        Some(object)
    }

    /// A trimmed single-line string (cover titles may keep their line breaks).
    pub(super) fn text(&mut self, object: &Map<String, Value>, key: &str, path: &str, max: usize, required: bool, lines: bool) -> String {
        let at = format!("{path}.{key}");
        let value = match object.get(key) {
            None | Some(Value::Null) => {
                if required {
                    self.add(&at, "is required.");
                }
                return String::new();
            }
            Some(Value::String(value)) => value,
            Some(_) => {
                self.add(&at, "must be a string.");
                return String::new();
            }
        };
        if value.chars().any(|c| c.is_control() && !(lines && c == '\n')) {
            self.add(&at, if lines { "has control characters. Only \\n is allowed." } else { "must be one line without control characters." });
            return String::new();
        }
        let clean = value
            .split('\n')
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if clean.is_empty() && required {
            self.add(&at, "can’t be empty.");
        }
        let length = clean.chars().count();
        if length > max {
            self.add(&at, format!("is {length} characters long. The most is {max}."));
        }
        clean
    }

    fn color(&mut self, object: &Map<String, Value>, key: &str, path: &str) -> Option<(String, [f64; 3])> {
        let found = object.get(key).and_then(Value::as_str).and_then(|value| Some((value.to_ascii_lowercase(), hex(value)?)));
        if found.is_none() {
            self.add(&format!("{path}.{key}"), "must be a colour written as \"#rrggbb\".");
        }
        found
    }

    fn cover(&mut self, value: &Value, path: &str) -> Value {
        let Some(object) = self.object(value, path, &["title", "caption", "paper", "ink", "accent", "pattern", "photo"]) else {
            return Value::Null;
        };
        let title = self.text(object, "title", path, MAX_COVER_TITLE, true, true);
        if title.split('\n').count() > 4 {
            self.add(&format!("{path}.title"), "can have at most 4 lines.");
        }
        let caption = self.text(object, "caption", path, MAX_COVER_CAPTION, false, false);
        let (paper, ink) = (self.color(object, "paper", path), self.color(object, "ink", path));
        if let (Some((_, paper)), Some((_, ink))) = (&paper, &ink) {
            let ratio = contrast(*paper, *ink);
            if ratio < MIN_CONTRAST {
                self.add(&format!("{path}.ink"), format!("is too close to paper to read (contrast {ratio:.1}, needs {MIN_CONTRAST:.1} or more)."));
            }
        }
        let accent = match object.get("accent") {
            None | Some(Value::Null) => paper.clone(),
            Some(_) => self.color(object, "accent", path),
        };
        let pattern = object.get("pattern").and_then(Value::as_str).filter(|name| PATTERNS.contains(name));
        if pattern.is_none() {
            self.add(&format!("{path}.pattern"), format!("must be one of: {}.", PATTERNS.join(", ")));
        }
        let photo = match object.get("photo") {
            None | Some(Value::Null) => None,
            Some(Value::String(url)) if safe_thumbnail_url(Some(url.clone())).is_some() => Some(url.clone()),
            Some(_) => {
                self.add(&format!("{path}.photo"), "must be null, or artwork picked in Mint’s builder.");
                None
            }
        };
        json!({
            "title": title, "caption": caption, "paper": paper.map(|c| c.0), "ink": ink.map(|c| c.0),
            "accent": accent.map(|c| c.0), "pattern": pattern, "photo": photo,
        })
    }

    fn tracks(&mut self, value: Option<&Value>, path: &str, chart: bool) -> Vec<(String, String)> {
        let at = format!("{path}.tracks");
        if chart {
            if value.is_some_and(|value| value.as_array().is_none_or(|rows| !rows.is_empty())) {
                self.add(&at, "must be left out: a chart fills itself.");
            }
            return Vec::new();
        }
        let Some(rows) = value.and_then(Value::as_array) else {
            self.add(&at, "must be a list of {\"title\", \"artist\"} objects.");
            return Vec::new();
        };
        if rows.is_empty() || rows.len() > MAX_TRACKS {
            self.add(&at, format!("has {} songs. Use 1 to {MAX_TRACKS}.", rows.len()));
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut tracks = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let at = format!("{at}[{index}]");
            let Some(object) = self.object(row, &at, &["title", "artist"]) else { continue };
            let title = self.text(object, "title", &at, MAX_SONG_TEXT, true, false);
            let artist = self.text(object, "artist", &at, MAX_SONG_TEXT, true, false);
            if title.is_empty() || artist.is_empty() {
                continue;
            }
            if !seen.insert((title.to_lowercase(), artist.to_lowercase())) {
                self.add(&at, format!("repeats “{title}” by {artist}. List each song once."));
            }
            tracks.push((title, artist));
        }
        tracks
    }

    fn station(&mut self, value: &Value, path: &str, chart: bool) -> Option<Spec> {
        let object = self.object(
            value,
            path,
            &["id", "kind", "title", "subtitle", "description", "category", "published", "cover", "tracks"],
        )?;
        let title = self.text(object, "title", path, MAX_TITLE, true, false);
        let id = match object.get("id") {
            None | Some(Value::Null) => {
                let made = slug(&title);
                if made.is_none() && !title.is_empty() {
                    self.add(&format!("{path}.id"), "is required when the title has no English letters or digits, e.g. \"night-drive\".");
                }
                made.unwrap_or_default()
            }
            Some(Value::String(id)) if valid_id(id) => id.clone(),
            Some(_) => {
                self.add(&format!("{path}.id"), "must be lowercase words joined by dashes, e.g. \"night-drive\".");
                String::new()
            }
        };
        let kind = match object.get("kind") {
            None | Some(Value::Null) => "station",
            Some(Value::String(kind)) if !chart && matches!(kind.as_str(), "station" | "mixtape") => kind,
            Some(Value::String(kind)) if chart && kind == "chart" => kind,
            Some(_) => {
                self.add(&format!("{path}.kind"), if chart { "must stay \"chart\"." } else { "must be \"station\" or \"mixtape\"." });
                "station"
            }
        }
        .to_owned();
        let published = match object.get("published") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => {
                self.add(&format!("{path}.published"), "must be true or false.");
                None
            }
        };
        let subtitle = self.text(object, "subtitle", path, MAX_SUBTITLE, false, false);
        let description = self.text(object, "description", path, MAX_DESCRIPTION, false, false);
        let category = self.text(object, "category", path, MAX_CATEGORY, false, false);
        let cover = match object.get("cover") {
            None | Some(Value::Null) => default_cover(&title, &kind),
            Some(value) => self.cover(value, &format!("{path}.cover")),
        };
        let tracks = self.tracks(object.get("tracks"), path, chart);
        Some(Spec {
            id,
            kind,
            title,
            subtitle,
            description,
            category: if category.is_empty() { "Stations".to_owned() } else { category },
            published,
            cover,
            tracks,
        })
    }
}

/// One station from the builder.
pub(super) fn station(value: &Value, chart: bool) -> Result<Spec, Vec<Problem>> {
    let mut reader = Reader { problems: Vec::new() };
    let spec = reader.station(value, "station", chart);
    match spec {
        Some(spec) if reader.problems.is_empty() => Ok(spec),
        _ => Err(reader.problems),
    }
}

/// Agents like to wrap JSON in a fence; the fence carries no meaning, so only the inside is read.
fn unfenced(text: &str) -> &str {
    let text = text.trim().trim_start_matches('\u{feff}');
    let Some(rest) = text.strip_prefix("```") else { return text };
    let body = rest.split_once('\n').map_or("", |(_, body)| body).trim_end();
    body.strip_suffix("```").unwrap_or(body).trim()
}

/// The JSON in a pasted answer, or where it breaks off.
pub(super) fn pasted(text: &str) -> Result<Value, Vec<Problem>> {
    serde_json::from_str(unfenced(text)).map_err(|failure| {
        let reason = failure.to_string();
        let reason = reason.split(" at line ").next().unwrap_or("not valid JSON").to_owned();
        vec![Problem::new(
            format!("line {}, column {}", failure.line(), failure.column()),
            format!("This isn’t valid JSON: {reason}."),
        )]
    })
}

/// A whole pasted answer: `{"version": 1, "stations": [...]}`.
pub(super) fn import(text: &str) -> Result<Vec<Spec>, Vec<Problem>> {
    let value = pasted(text)?;
    let mut reader = Reader { problems: Vec::new() };
    let Some(object) = reader.object(&value, "$", &["version", "stations"]) else {
        return Err(reader.problems);
    };
    if object.get("version") != Some(&json!(1)) {
        reader.add("$.version", "must be 1.");
    }
    let mut specs = Vec::new();
    match object.get("stations").and_then(Value::as_array) {
        Some(rows) if (1..=MAX_STATIONS).contains(&rows.len()) => {
            let mut ids = HashSet::new();
            for (index, row) in rows.iter().enumerate() {
                let path = format!("stations[{index}]");
                if let Some(spec) = reader.station(row, &path, false) {
                    if !spec.id.is_empty() && !ids.insert(spec.id.clone()) {
                        reader.add(&format!("{path}.id"), format!("\"{}\" is used by another station in this answer.", spec.id));
                    }
                    specs.push(spec);
                }
            }
        }
        Some(rows) => reader.add("stations", format!("has {} stations. Use 1 to {MAX_STATIONS}.", rows.len())),
        None => reader.add("stations", "must be a list of stations."),
    }
    if reader.problems.is_empty() { Ok(specs) } else { Err(reader.problems) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(result: Result<Vec<Spec>, Vec<Problem>>) -> Vec<String> {
        result.unwrap_err().into_iter().map(|problem| problem.path).collect()
    }

    #[test]
    fn a_minimal_answer_is_completed_and_a_fence_is_ignored() {
        let text = "```json\n{\"version\":1,\"stations\":[{\"title\":\"Café  Après-Midi\",\"tracks\":[{\"title\":\" 1901 \",\"artist\":\"Phoenix\"}]}]}\n```";
        let specs = import(text).unwrap();
        assert_eq!(specs[0].id, "cafe-apres-midi");
        assert_eq!(specs[0].title, "Café Après-Midi");
        assert_eq!(specs[0].category, "Stations");
        assert_eq!(specs[0].tracks, [("1901".to_owned(), "Phoenix".to_owned())]);
        // A generated cover has to satisfy the same rules as a supplied one.
        let cover = json!({"title":"X","cover":specs[0].cover,"tracks":[{"title":"a","artist":"b"}]});
        assert!(station(&cover, false).is_ok());
    }

    #[test]
    fn syntax_errors_say_where() {
        let problems = import("{\"version\":1,\n\"stations\":[}").unwrap_err();
        assert!(problems[0].path.starts_with("line 2, column"), "{problems:?}");
    }

    #[test]
    fn every_problem_is_reported_with_its_path() {
        let text = json!({"version": 2, "extra": 1, "stations": [
            {"id": "Bad Id", "title": "", "kind": "chart", "mood": "x", "tracks": [
                {"title": "A", "artist": "B"}, {"title": "a", "artist": "b"}, {"title": "C"}, 4
            ], "cover": {"title": "X", "paper": "#ffffff", "ink": "#eeeeee", "pattern": "swirl", "photo": "http://evil"}},
            {"title": "Empty", "tracks": []}
        ]})
        .to_string();
        let found = paths(import(&text));
        for path in [
            "$.extra", "$.version", "stations[0].mood", "stations[0].id", "stations[0].title", "stations[0].kind",
            "stations[0].cover.ink", "stations[0].cover.pattern", "stations[0].cover.photo",
            "stations[0].tracks[1]", "stations[0].tracks[2].artist", "stations[0].tracks[3]", "stations[1].tracks",
        ] {
            assert!(found.contains(&path.to_owned()), "missing {path} in {found:?}");
        }
    }

    #[test]
    fn duplicate_ids_and_chart_tracks_are_refused() {
        let one = json!({"title": "Night Drive", "tracks": [{"title": "A", "artist": "B"}]});
        let text = json!({"version": 1, "stations": [one, one]}).to_string();
        assert_eq!(paths(import(&text)), ["stations[1].id"]);
        let chart = json!({"title": "Top", "kind": "chart", "tracks": [{"title": "A", "artist": "B"}]});
        assert_eq!(station(&chart, true).unwrap_err()[0].path, "station.tracks");
        assert!(station(&json!({"title": "Top", "kind": "chart"}), true).is_ok());
    }
}
