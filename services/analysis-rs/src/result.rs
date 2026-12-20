use serde::Deserialize;
use serde_json::{json, Map, Number, Value};
use std::collections::HashSet;
use std::fmt;

/// Canonicalized, schema-validated measured data. It cannot be deserialized unchecked.
#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedAnalysis(Value);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError;

/// Maximum JSON object/array nesting, including the root.
pub const MAX_JSON_DEPTH: usize = 128;

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid TrackAnalysis")
    }
}
impl std::error::Error for ValidationError {}

type Check = fn(&mut Value) -> Result;
type Result = std::result::Result<(), ValidationError>;

impl ValidatedAnalysis {
    /// Parses JSON without replacing unpaired surrogate escapes.
    pub fn from_json_str(text: &str) -> std::result::Result<Self, ValidationError> {
        let safe_text = Self::mask_serde_keys(text)?;
        let mut deserializer = serde_json::Deserializer::from_str(&safe_text);
        deserializer.disable_recursion_limit();
        let value = Value::deserialize(serde_stacker::Deserializer::new(&mut deserializer))
            .map_err(|_| ValidationError)?;
        if deserializer.end().is_err() {
            discard(value);
            return Err(ValidationError);
        }
        Self::parse(value)
    }

    /// Validates and strips unknown object fields, applying Zod defaults.
    /// JSON text containing lone surrogates must be rejected before this call.
    fn parse(mut value: Value) -> std::result::Result<Self, ValidationError> {
        let validated = match value.get("version").and_then(Value::as_f64) {
            Some(1.0) => analysis(&mut value, false),
            Some(2.0) => analysis(&mut value, true),
            Some(3.0) => analysis_v3(&mut value),
            _ => Err(ValidationError),
        };
        if let Err(error) = validated {
            discard(value);
            return Err(error);
        }
        Ok(Self(value))
    }

    // serde_json's arbitrary-precision deserializer reserves these object keys.
    // They are not schema fields, so mask them before decoding and strip them normally.
    fn mask_serde_keys(text: &str) -> std::result::Result<String, ValidationError> {
        let bytes = text.as_bytes();
        let mut keys = HashSet::new();
        let mut reserved = Vec::new();
        let mut i = 0;
        let mut depth = 0;
        while i < bytes.len() {
            if bytes[i] != b'"' {
                match bytes[i] {
                    b'{' | b'[' => {
                        depth += 1;
                        if depth > MAX_JSON_DEPTH {
                            return Err(ValidationError);
                        }
                    }
                    b'}' | b']' => {
                        if depth == 0 {
                            return Err(ValidationError);
                        }
                        depth -= 1;
                    }
                    _ => {}
                }
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            if i >= bytes.len() {
                return Err(ValidationError);
            }
            i += 1;
            let value: String =
                serde_json::from_str(&text[start..i]).map_err(|_| ValidationError)?;
            let mut next = i;
            while next < bytes.len() && matches!(bytes[next], b' ' | b'\n' | b'\r' | b'\t') {
                next += 1;
            }
            if next < bytes.len() && bytes[next] == b':' {
                if matches!(
                    value.as_str(),
                    "$serde_json::private::Number" | "$serde_json::private::RawValue"
                ) {
                    reserved.push((start, i));
                }
                keys.insert(value);
            }
        }
        let mut index = 0;
        let placeholder = loop {
            let candidate = format!("__mint_reserved_json_key_{index}");
            if !keys.contains(&candidate) {
                break candidate;
            }
            index += 1;
        };
        let mut result = String::with_capacity(text.len());
        let mut previous = 0;
        for (start, end) in reserved {
            result.push_str(&text[previous..start]);
            result.push('"');
            result.push_str(&placeholder);
            result.push('"');
            previous = end;
        }
        result.push_str(&text[previous..]);
        Ok(result)
    }

    pub fn as_json(&self) -> &Value {
        &self.0
    }

    pub fn version(&self) -> i32 {
        match self.0["version"].as_f64() {
            Some(1.0) => 1,
            Some(3.0) => 3,
            _ => 2,
        }
    }
}

fn object(value: &mut Value) -> std::result::Result<&mut Map<String, Value>, ValidationError> {
    value.as_object_mut().ok_or(ValidationError)
}

fn discard(value: Value) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(values) => pending.extend(values),
            Value::Object(values) => pending.extend(values.into_values()),
            _ => {}
        }
    }
}

fn fields(value: &mut Value, required: &[(&str, Check)], optional: &[(&str, Check)]) -> Result {
    let map = object(value)?;
    for (name, check) in required {
        check(map.get_mut(*name).ok_or(ValidationError)?)?;
    }
    for (name, check) in optional {
        if let Some(value) = map.get_mut(*name) {
            check(value)?;
        }
    }
    let unknown: Vec<_> = map
        .keys()
        .filter(|name| {
            !required
                .iter()
                .chain(optional)
                .any(|(key, _)| *key == *name)
        })
        .cloned()
        .collect();
    for key in unknown {
        discard(map.remove(&key).expect("existing key"));
    }
    Ok(())
}

fn defaults(value: &mut Value, values: &[(&str, Value)]) -> Result {
    let map = object(value)?;
    for (key, value) in values {
        map.entry(*key).or_insert_with(|| value.clone());
    }
    Ok(())
}

fn number(value: &mut Value, min: f64, max: f64) -> Result {
    let n = value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or(ValidationError)?;
    if n < min || n > max {
        return Err(ValidationError);
    }
    *value = Value::Number(if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0 {
        Number::from(n as i64)
    } else {
        Number::from_f64(n).ok_or(ValidationError)?
    });
    Ok(())
}
fn finite(v: &mut Value) -> Result {
    number(v, f64::MIN, f64::MAX)
}
fn nonnegative(v: &mut Value) -> Result {
    number(v, 0.0, f64::MAX)
}
fn positive(v: &mut Value) -> Result {
    nonnegative(v)?;
    if v.as_f64().unwrap() <= 0.0 {
        return Err(ValidationError);
    }
    Ok(())
}
fn bytes(v: &mut Value) -> Result {
    number(v, 1.0, 9_007_199_254_740_991.0)?;
    if v.as_f64().unwrap().fract() != 0.0 {
        return Err(ValidationError);
    }
    Ok(())
}
fn confidence(v: &mut Value) -> Result {
    number(v, 0.0, 1.0)
}
fn lufs(v: &mut Value) -> Result {
    number(v, -120.0, 20.0)
}
fn peak_db(v: &mut Value) -> Result {
    number(v, -150.0, 30.0)
}
fn range100(v: &mut Value) -> Result {
    number(v, 0.0, 100.0)
}
fn bpm(v: &mut Value) -> Result {
    number(v, 40.0, 220.0)
}
fn contour(v: &mut Value) -> Result {
    number(v, -96.0, 6.0)
}
fn nullable(v: &mut Value, check: Check) -> Result {
    if v.is_null() {
        Ok(())
    } else {
        check(v)
    }
}
fn nullable_lufs(v: &mut Value) -> Result {
    nullable(v, lufs)
}
fn nullable_peak(v: &mut Value) -> Result {
    nullable(v, peak_db)
}
fn nullable_100(v: &mut Value) -> Result {
    nullable(v, range100)
}
fn nullable_bpm(v: &mut Value) -> Result {
    nullable(v, bpm)
}
fn nullable_nonnegative(v: &mut Value) -> Result {
    nullable(v, nonnegative)
}

fn string(v: &mut Value, min: usize, max: usize) -> Result {
    let s = v.as_str().ok_or(ValidationError)?;
    let length = s.chars().count();
    if length < min || length > max {
        return Err(ValidationError);
    }
    Ok(())
}
fn literal(v: &mut Value, expected: &str) -> Result {
    if v.as_str() == Some(expected) {
        Ok(())
    } else {
        Err(ValidationError)
    }
}
fn choices(v: &mut Value, allowed: &[&str]) -> Result {
    if v.as_str().is_some_and(|s| allowed.contains(&s)) {
        Ok(())
    } else {
        Err(ValidationError)
    }
}
fn string20(v: &mut Value) -> Result {
    string(v, 0, 20)
}
fn nullable_string20(v: &mut Value) -> Result {
    nullable(v, string20)
}
fn string60(v: &mut Value) -> Result {
    string(v, 1, 60)
}
fn string120(v: &mut Value) -> Result {
    string(v, 1, 120)
}
fn string300(v: &mut Value) -> Result {
    string(v, 0, 300)
}
fn sha(v: &mut Value) -> Result {
    let s = v.as_str().ok_or(ValidationError)?;
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ValidationError);
    }
    Ok(())
}
fn datetime(v: &mut Value) -> Result {
    let s = v.as_str().ok_or(ValidationError)?;
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b.last() != Some(&b'Z')
        || ![0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .iter()
            .all(|i| b[*i].is_ascii_digit())
        || (b.len() > 20
            && (b[19] != b'.'
                || b.len() == 21
                || !b[20..b.len() - 1].iter().all(u8::is_ascii_digit)))
    {
        return Err(ValidationError);
    }
    let dec = |a: usize, n: usize| {
        b[a..a + n]
            .iter()
            .fold(0u32, |v, c| v * 10 + u32::from(c - b'0'))
    };
    let (year, month, day, hour, minute, second) = (
        dec(0, 4),
        dec(5, 2),
        dec(8, 2),
        dec(11, 2),
        dec(14, 2),
        dec(17, 2),
    );
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if day == 0 || day > days || hour > 23 || minute > 59 || second > 59 {
        return Err(ValidationError);
    }
    Ok(())
}
fn array(v: &mut Value, min: usize, max: usize, check: Check) -> Result {
    let a = v.as_array_mut().ok_or(ValidationError)?;
    if a.len() < min || a.len() > max {
        return Err(ValidationError);
    }
    for item in a {
        check(item)?;
    }
    Ok(())
}
fn waveform(v: &mut Value) -> Result {
    array(v, 1, 256, confidence)
}
fn fade(v: &mut Value) -> Result {
    array(v, 1, 60, contour)
}
fn vector25(v: &mut Value) -> Result {
    array(v, 25, 25, finite)
}
fn vector64(v: &mut Value) -> Result {
    array(v, 64, 64, finite)
}
fn notes12(v: &mut Value) -> Result {
    array(v, 0, 12, string300)
}
fn notes16(v: &mut Value) -> Result {
    array(v, 0, 16, string300)
}
fn fingerprint(v: &mut Value) -> Result {
    fields(
        v,
        &[("sha256", sha), ("bytes", bytes), ("mtimeMs", nonnegative)],
        &[],
    )
}
fn energy1(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("rms", nonnegative),
            ("peak", nonnegative),
            ("dynamicRangeDb", nonnegative),
        ],
        &[],
    )
}
fn energy2(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("rms", nonnegative),
            ("peak", nonnegative),
            ("dynamicRangeDb", nonnegative),
        ],
        &[
            ("spectralCentroidHz", nonnegative),
            ("spectralRolloffHz", nonnegative),
            ("spectralFlux", nonnegative),
            ("spectralFlatness", confidence),
            ("zeroCrossingRate", confidence),
        ],
    )
}
fn tempo1(v: &mut Value) -> Result {
    fields(v, &[("bpm", nullable_bpm), ("confidence", confidence)], &[])
}
fn time_signature(v: &mut Value) -> Result {
    choices(v, &["4/4", "3/4", "6/8"])
}
fn tempo2(v: &mut Value) -> Result {
    defaults(
        v,
        &[
            ("tempoStability", json!(0)),
            ("firstDownbeatSec", json!(0)),
            ("beatIntervalSec", Value::Null),
            ("timeSignature", json!("4/4")),
        ],
    )?;
    fields(
        v,
        &[
            ("bpm", nullable_bpm),
            ("confidence", confidence),
            ("tempoStability", confidence),
            ("firstDownbeatSec", nullable_nonnegative),
            ("beatIntervalSec", nullable_nonnegative),
            ("timeSignature", time_signature),
        ],
        &[],
    )
}
fn key1(v: &mut Value) -> Result {
    fields(
        v,
        &[("name", nullable_string20), ("confidence", confidence)],
        &[],
    )
}
fn wheel(v: &mut Value, suffixes: &[u8]) -> Result {
    let s = v.as_str().ok_or(ValidationError)?.as_bytes();
    if s.len() < 2 || s.len() > 3 || !suffixes.contains(s.last().ok_or(ValidationError)?) {
        return Err(ValidationError);
    }
    let num = &s[..s.len() - 1];
    if !matches!(
        num,
        b"1" | b"2" | b"3" | b"4" | b"5" | b"6" | b"7" | b"8" | b"9" | b"10" | b"11" | b"12"
    ) {
        return Err(ValidationError);
    }
    Ok(())
}
fn camelot(v: &mut Value) -> Result {
    if v.is_null() {
        Ok(())
    } else {
        wheel(v, b"AB")
    }
}
fn open_key(v: &mut Value) -> Result {
    if v.is_null() {
        Ok(())
    } else {
        wheel(v, b"dm")
    }
}
fn scale(v: &mut Value) -> Result {
    if v.is_null() {
        Ok(())
    } else {
        choices(v, &["major", "minor"])
    }
}
fn key2(v: &mut Value) -> Result {
    defaults(
        v,
        &[
            ("camelot", Value::Null),
            ("openKey", Value::Null),
            ("scale", Value::Null),
        ],
    )?;
    fields(
        v,
        &[
            ("name", nullable_string20),
            ("confidence", confidence),
            ("camelot", camelot),
            ("openKey", open_key),
            ("scale", scale),
        ],
        &[],
    )
}
fn structure(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("introEndSec", nonnegative),
            ("outroStartSec", nonnegative),
            ("firstPeakSec", nonnegative),
            ("fadeInContourDb", fade),
            ("fadeOutContourDb", fade),
        ],
        &[],
    )
}
fn genre(v: &mut Value) -> Result {
    fields(
        v,
        &[("name", string60), ("confidence", confidence)],
        &[("subgenre", string60)],
    )
}
fn genres(v: &mut Value) -> Result {
    array(v, 0, 4, genre)
}
fn mood_name(v: &mut Value) -> Result {
    choices(
        v,
        &[
            "energetic",
            "chill",
            "dark",
            "uplifting",
            "melancholic",
            "aggressive",
            "acoustic",
            "party",
            "focus",
        ],
    )
}
fn mood(v: &mut Value) -> Result {
    fields(v, &[("name", mood_name), ("confidence", confidence)], &[])
}
fn moods(v: &mut Value) -> Result {
    array(v, 0, 4, mood)
}
fn vocal_label(v: &mut Value) -> Result {
    choices(v, &["vocal", "instrumental", "spoken-word"])
}
fn vocal(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("label", vocal_label),
            ("vocalPresence", confidence),
            ("confidence", confidence),
        ],
        &[],
    )
}
fn classification(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("genres", genres),
            ("moods", moods),
            ("valence", confidence),
            ("arousal", confidence),
            ("danceability", confidence),
            ("voiceInstrumental", vocal),
        ],
        &[],
    )
}
fn method1(v: &mut Value) -> Result {
    literal(v, "audio-descriptors-v1")
}
fn method2(v: &mut Value) -> Result {
    literal(v, "audio-embedding-v2")
}
fn similarity1(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("method", method1),
            ("vector", vector25),
            ("confidence", confidence),
        ],
        &[],
    )
}
fn similarity2(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("method", method2),
            ("vector", vector64),
            ("confidence", confidence),
        ],
        &[],
    )
}
fn engine1(v: &mut Value) -> Result {
    literal(v, "ffmpeg+mint-dsp")
}
fn sample1(v: &mut Value) -> Result {
    if v.as_f64() == Some(8000.0) {
        number(v, 8000.0, 8000.0)
    } else {
        Err(ValidationError)
    }
}
fn sample2(v: &mut Value) -> Result {
    if matches!(v.as_f64(), Some(16000.0 | 22050.0)) {
        finite(v)
    } else {
        Err(ValidationError)
    }
}
fn provenance1(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("engine", engine1),
            ("sampleRate", sample1),
            ("notes", notes12),
        ],
        &[],
    )
}
fn provenance2(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("engine", string120),
            ("sampleRate", sample2),
            ("notes", notes16),
        ],
        &[],
    )
}
fn algorithm1(v: &mut Value) -> Result {
    literal(v, "mint-dsp-v1")
}
fn algorithm2(v: &mut Value) -> Result {
    literal(v, "mint-dsp-v2")
}
fn version1(v: &mut Value) -> Result {
    number(v, 1.0, 1.0)
}
fn version2(v: &mut Value) -> Result {
    number(v, 2.0, 2.0)
}
fn analysis(v: &mut Value, v2: bool) -> Result {
    if v2 {
        defaults(
            v,
            &[
                ("lraLu", Value::Null),
                ("shortTermMaxLufs", Value::Null),
                ("crestFactorDb", Value::Null),
            ],
        )?;
    }
    let mut required: Vec<(&str, Check)> = vec![
        ("version", if v2 { version2 } else { version1 }),
        ("algorithm", if v2 { algorithm2 } else { algorithm1 }),
        ("fingerprint", fingerprint),
        ("measuredAt", datetime),
        ("durationSec", positive),
        ("integratedLufs", nullable_lufs),
        ("truePeakDbtp", nullable_peak),
        ("leadingSilenceSec", nonnegative),
        ("trailingSilenceSec", nonnegative),
        ("energy", if v2 { energy2 } else { energy1 }),
        ("waveform", waveform),
        ("tempo", if v2 { tempo2 } else { tempo1 }),
        ("key", if v2 { key2 } else { key1 }),
        ("similarity", if v2 { similarity2 } else { similarity1 }),
        ("provenance", if v2 { provenance2 } else { provenance1 }),
    ];
    if v2 {
        required.extend([
            ("lraLu", nullable_100 as Check),
            ("shortTermMaxLufs", nullable_lufs),
            ("crestFactorDb", nullable_100),
            ("structure", structure),
            ("classification", classification),
        ]);
    }
    fields(v, &required, &[])
}

fn algorithm3(v: &mut Value) -> Result {
    literal(v, "mint-dsp-v3")
}
fn version3(v: &mut Value) -> Result {
    number(v, 3.0, 3.0)
}
fn seconds(v: &mut Value) -> Result {
    number(v, 0.0, 86_400.0)
}
fn base64(v: &mut Value, max: usize) -> Result {
    let s = v.as_str().ok_or(ValidationError)?;
    let body = s.trim_end_matches('=');
    if s.len() > max
        || s.len() - body.len() > 2
        || !body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        return Err(ValidationError);
    }
    Ok(())
}
fn base64_curve(v: &mut Value) -> Result {
    base64(v, 131_072)
}
fn beats(v: &mut Value) -> Result {
    array(v, 0, 16_384, seconds)
}
fn downbeats(v: &mut Value) -> Result {
    array(v, 0, 4_096, seconds)
}
fn beats_per_bar(v: &mut Value) -> Result {
    if matches!(v.as_f64(), Some(3.0 | 4.0)) {
        Ok(())
    } else {
        Err(ValidationError)
    }
}
fn rhythm(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("beats", beats),
            ("downbeats", downbeats),
            ("beatsPerBar", beats_per_bar),
            ("confidence", confidence),
        ],
        &[],
    )
}
fn section_label(v: &mut Value) -> Result {
    let s = v.as_str().ok_or(ValidationError)?.as_bytes();
    if s.len() == 1 && (b'A'..=b'L').contains(&s[0]) {
        Ok(())
    } else {
        Err(ValidationError)
    }
}
fn section_db(v: &mut Value) -> Result {
    number(v, -96.0, 6.0)
}
fn section(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("startSec", seconds),
            ("endSec", seconds),
            ("label", section_label),
            ("energy", confidence),
            ("loudnessDb", section_db),
        ],
        &[],
    )
}
fn sections(v: &mut Value) -> Result {
    array(v, 0, 64, section)
}
fn hook(v: &mut Value) -> Result {
    if v.is_null() {
        return Ok(());
    }
    fields(
        v,
        &[
            ("startSec", seconds),
            ("endSec", seconds),
            ("confidence", confidence),
        ],
        &[],
    )
}
fn hop(v: &mut Value) -> Result {
    number(v, 0.02, 2.0)
}
fn timeline(v: &mut Value) -> Result {
    if v.is_null() {
        return Ok(());
    }
    fields(
        v,
        &[
            ("hopSec", hop),
            ("loudness", base64_curve),
            ("low", base64_curve),
            ("mid", base64_curve),
            ("high", base64_curve),
        ],
        &[],
    )
}
fn attribute_source(v: &mut Value) -> Result {
    choices(v, &["dsp", "model"])
}
fn attributes(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("energy", confidence),
            ("valence", confidence),
            ("danceability", confidence),
            ("acousticness", confidence),
            ("instrumentalness", confidence),
            ("speechiness", confidence),
            ("liveness", confidence),
            ("source", attribute_source),
        ],
        &[],
    )
}
fn chromaprint_algorithm(v: &mut Value) -> Result {
    number(v, 2.0, 2.0)
}
fn day_positive(v: &mut Value) -> Result {
    positive(v)?;
    number(v, 0.0, 86_400.0)
}
fn chromaprint_fingerprint(v: &mut Value) -> Result {
    base64(v, 65_536)
}
fn chromaprint(v: &mut Value) -> Result {
    if v.is_null() {
        return Ok(());
    }
    fields(
        v,
        &[
            ("algorithm", chromaprint_algorithm),
            ("durationSec", day_positive),
            ("fingerprint", chromaprint_fingerprint),
        ],
        &[],
    )
}
fn embedding_dim(v: &mut Value) -> Result {
    number(v, 8.0, 2048.0)?;
    if v.as_f64().is_some_and(|n| n.fract() == 0.0) {
        Ok(())
    } else {
        Err(ValidationError)
    }
}
fn embedding_encoding(v: &mut Value) -> Result {
    literal(v, "f16le-base64")
}
fn embedding_vector(v: &mut Value) -> Result {
    base64(v, 16_384)
}
fn embedding(v: &mut Value) -> Result {
    if v.is_null() {
        return Ok(());
    }
    fields(
        v,
        &[
            ("model", string120),
            ("dim", embedding_dim),
            ("encoding", embedding_encoding),
            ("vector", embedding_vector),
        ],
        &[],
    )
}
fn string80(v: &mut Value) -> Result {
    string(v, 1, 80)
}
fn tag_kind(v: &mut Value) -> Result {
    choices(v, &["genre", "mood", "theme", "instrument", "attribute"])
}
fn tag(v: &mut Value) -> Result {
    fields(
        v,
        &[
            ("name", string80),
            ("kind", tag_kind),
            ("score", confidence),
            ("source", string80),
        ],
        &[],
    )
}
fn tags(v: &mut Value) -> Result {
    array(v, 0, 64, tag)
}
fn string60_or_null(v: &mut Value) -> Result {
    if v.is_null() {
        Ok(())
    } else {
        string120(v)
    }
}
fn tiers(v: &mut Value) -> Result {
    fields(v, &[("dsp", string60), ("ml", string60_or_null)], &[])
}
const V3_FIELDS: [(&str, Check); 9] = [
    ("rhythm", rhythm),
    ("sections", sections),
    ("hook", hook),
    ("timeline", timeline),
    ("attributes", attributes),
    ("chromaprint", chromaprint),
    ("embedding", embedding),
    ("tags", tags),
    ("tiers", tiers),
];

/// v3 is the v2 schema with `version`/`algorithm` replaced and the v3 fields
/// required (nullable fields must be present, as with Zod `.nullable()`).
fn analysis_v3(v: &mut Value) -> Result {
    let map = object(v)?;
    let mut extra = Vec::with_capacity(V3_FIELDS.len());
    for (key, check) in V3_FIELDS {
        extra.push((key, check, map.remove(key)));
    }
    let version = map.insert("version".into(), json!(2));
    let algorithm = map.insert("algorithm".into(), json!("mint-dsp-v2"));
    let base = analysis(v, true);
    let map = object(v)?;
    map.insert("version".into(), version.unwrap_or(Value::Null));
    map.insert("algorithm".into(), algorithm.unwrap_or(Value::Null));
    let mut missing = false;
    for (key, _, value) in &mut extra {
        match value.take() {
            Some(value) => {
                map.insert((*key).into(), value);
            }
            None => missing = true,
        }
    }
    base?;
    if missing {
        return Err(ValidationError);
    }
    version3(map.get_mut("version").ok_or(ValidationError)?)?;
    algorithm3(map.get_mut("algorithm").ok_or(ValidationError)?)?;
    for (key, check, _) in extra {
        check(map.get_mut(key).ok_or(ValidationError)?)?;
    }
    Ok(())
}
