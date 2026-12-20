use mint_analysis_lease::{ValidatedAnalysis, MAX_JSON_DEPTH};
use serde_json::Value;

#[test]
fn node_zod_scalar_string_corpus() {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    assert!(corpus.len() > 100);
    for case in corpus {
        let name = case["name"].as_str().unwrap();
        let actual =
            ValidatedAnalysis::from_json_str(&serde_json::to_string(&case["input"]).unwrap());
        if case["expected"].is_null() {
            assert!(actual.is_err(), "{name}: expected rejection");
        } else {
            assert_eq!(
                actual
                    .unwrap_or_else(|_| panic!("{name}: rejected"))
                    .as_json(),
                &case["expected"],
                "{name}"
            );
        }
    }
}

#[test]
fn json_overflow_is_stripped_only_from_unknown_fields() {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    let input = &corpus.iter().find(|c| c["name"] == "v1 baseline").unwrap()["input"];
    let raw = serde_json::to_string(input).unwrap();
    let unknown = raw.replacen('{', "{\"unknown\":1e400,", 1);
    let value = serde_json::from_str::<Value>(&unknown).unwrap();
    assert!(ValidatedAnalysis::from_json_str(&serde_json::to_string(&value).unwrap()).is_ok());
    let mut value = input.clone();
    value["durationSec"] = serde_json::from_str::<Value>("1e400").unwrap();
    assert!(ValidatedAnalysis::from_json_str(&serde_json::to_string(&value).unwrap()).is_err());
}

#[test]
fn json_string_entry_rejects_lone_surrogates_without_replacement() {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    let input = &corpus.iter().find(|c| c["name"] == "v1 baseline").unwrap()["input"];
    let raw = serde_json::to_string(input).unwrap();
    let invalid = raw.replacen('{', "{\"unknown\":\"\\ud800\",", 1);
    assert!(ValidatedAnalysis::from_json_str(&invalid).is_err());
    let invalid = raw.replace("\"name\":null", "\"name\":\"\\ud800\"");
    assert!(ValidatedAnalysis::from_json_str(&invalid).is_err());
    let valid = raw.replace("\"name\":null", "\"name\":\"\\ud83c\\udfb5\"");
    assert_eq!(
        ValidatedAnalysis::from_json_str(&valid).unwrap().as_json()["key"]["name"],
        "🎵"
    );
}

#[test]
fn deeply_nested_unknown_json_is_stripped_and_invalid_input_is_rejected() {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    let input = &corpus.iter().find(|c| c["name"] == "v1 baseline").unwrap()["input"];
    let raw = serde_json::to_string(input).unwrap();
    let nested = format!("{}0{}", "[".repeat(120), "]".repeat(120));
    let valid = raw.replacen('{', &format!("{{\"unknown\":{nested},"), 1);
    assert!(ValidatedAnalysis::from_json_str(&valid).is_ok());
    let invalid = raw.replace(
        "\"energy\":{",
        &format!("\"energy\":{nested},\"discarded\":{{"),
    );
    assert!(ValidatedAnalysis::from_json_str(&invalid).is_err());
    let malformed = raw.replacen(
        '{',
        &format!("{{\"unknown\":{}0{},", "[".repeat(120), "]".repeat(119)),
        1,
    );
    assert!(ValidatedAnalysis::from_json_str(&malformed).is_err());
}

#[test]
fn serde_reserved_keys_cannot_coerce_objects_to_numbers() {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    let input = &corpus.iter().find(|c| c["name"] == "v1 baseline").unwrap()["input"];
    let raw = serde_json::to_string(input).unwrap();
    let invalid = raw.replace(
        "\"durationSec\":1",
        "\"durationSec\":{\"$serde_json::private::Number\":\"1\"}",
    );
    assert!(ValidatedAnalysis::from_json_str(&invalid).is_err());
    let valid = raw.replace(
        "\"energy\":{",
        "\"energy\":{\"$serde_json::private::Number\":\"1\",",
    );
    assert!(ValidatedAnalysis::from_json_str(&valid).is_ok());
}

#[test]
fn malformed_deep_json_child() {
    if std::env::var("MINT_ANALYSIS_STACK_CHILD").as_deref() != Ok("1") {
        return;
    }
    for text in [
        format!("{}0{}", "[".repeat(250_000), "]".repeat(249_999)),
        format!("{}0{}", "{\"a\":".repeat(150_000), "}".repeat(149_999)),
    ] {
        assert!(ValidatedAnalysis::from_json_str(&text).is_err());
    }
}

#[test]
fn json_depth_bound_ignores_brackets_in_strings() {
    let corpus: Vec<Value> = serde_json::from_str(include_str!("node-schema-corpus.json")).unwrap();
    let input = &corpus.iter().find(|c| c["name"] == "v1 baseline").unwrap()["input"];
    let raw = serde_json::to_string(input).unwrap();
    let below = format!(
        "{}0{}",
        "[".repeat(MAX_JSON_DEPTH - 1),
        "]".repeat(MAX_JSON_DEPTH - 1)
    );
    assert!(ValidatedAnalysis::from_json_str(&raw.replacen(
        '{',
        &format!("{{\"unknown\":{below},"),
        1
    ))
    .is_ok());
    let above = format!(
        "{}0{}",
        "[".repeat(MAX_JSON_DEPTH),
        "]".repeat(MAX_JSON_DEPTH)
    );
    assert!(ValidatedAnalysis::from_json_str(&raw.replacen(
        '{',
        &format!("{{\"unknown\":{above},"),
        1
    ))
    .is_err());
    let brackets = "[".repeat(MAX_JSON_DEPTH * 2);
    let text = raw.replacen('{', &format!("{{\"unknown\":\"{brackets}\","), 1);
    assert!(ValidatedAnalysis::from_json_str(&text).is_ok());
}

#[test]
fn malformed_deep_json_does_not_abort_process() {
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "malformed_deep_json_child", "--nocapture"])
        .env("MINT_ANALYSIS_STACK_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "malformed JSON child exited: {}",
        child.status
    );
}
