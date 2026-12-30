//! `mint source` and `mint plugins` as another program uses them: without a terminal, with `--yes` and `--json`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

/// What it printed on its standard output, and whether it went well.
fn mint(folder: &Path, args: &[&str]) -> (Value, bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_mint"))
        .arg("--home")
        .arg(folder.join("home"))
        .args(args)
        .env("MINT_FREE_MUSIC_SOURCE", "off")
        .env("MINT_PLUGIN_KEY", folder.join("key"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let answer = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{args:?} printed {text:?}\n{}", String::from_utf8_lossy(&output.stderr)));
    (answer, output.status.success())
}

fn write(folder: &Path, version: &str, acts: &[&str]) {
    std::fs::create_dir_all(folder.join("plugin/bin")).unwrap();
    let manifest = json!({ "id": "bridge", "name": "Bridge", "version": version, "maker": "Ada", "description": "Connects Mint.", "protocol": 2,
        "does": ["link"], "runs_for": ["plugins"], "program": "bridge", "link": { "version": 1, "hears": ["song.played"], "acts": acts } });
    std::fs::write(folder.join("plugin/plugin.json"), manifest.to_string()).unwrap();
    let program = folder.join("plugin/bin/bridge");
    std::fs::write(&program, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn another_program_can_do_all_of_it_without_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let source = folder.join("source").display().to_string();
    let plugin = folder.join("plugin").display().to_string();
    let build = || mint(folder, &["source", "build", &source, "--plugin", &plugin, "--name", "Ada's", "--json"]);
    write(folder, "1.0", &["player.pause"]);
    let (list, well) = build();
    assert!(well && list["plugins"][0]["versions"][0]["link"]["acts"] == json!(["player.pause"]), "{list}");

    // Without a yes there is a sentence, and nothing happens.
    let (answer, well) = mint(folder, &["source", "add", &source, "--json"]);
    assert!(!well && answer["error"] == "pass --yes to confirm", "also with a terminal: {answer}");
    assert_eq!(mint(folder, &["source", "add", "--yes", "--json"]), (json!({ "error": "say the address of the source" }), false));
    let (answer, well) = mint(folder, &["source", "add", &source, "--yes", "--json"]);
    assert!(well && answer["ok"] == true, "{answer}");
    assert_eq!(mint(folder, &["source", "--json"]).0["items"][0]["name"], "Ada's");
    let item = || mint(folder, &["plugins", "list", "--json"]).0["items"][0].take();
    assert_eq!((&item()["id"], &item()["kind"], &item()["version"]), (&json!("bridge"), &json!("offered"), &json!("1.0")));
    assert_eq!(mint(folder, &["plugins", "install", "bridge", "--json"]), (json!({ "error": "pass --yes to confirm" }), false));
    let (answer, well) = mint(folder, &["plugins", "install", "bridge", "--yes", "--json"]);
    assert!(well && answer["lines"][0] == "Installed Bridge 1.0.", "{answer}");
    assert_eq!((&item()["kind"], &item()["state"], &item()["newer"]), (&json!("installed"), &json!("stopped"), &Value::Null));

    // An update that wants more waits for a yes.
    write(folder, "1.1", &["player.*"]);
    build();
    let (answer, well) = mint(folder, &["plugins", "update", "--json"]);
    assert!(well && answer["waiting"] == json!(["bridge"]) && item()["newer"] == "1.1", "{answer}");
    let (answer, well) = mint(folder, &["plugins", "update", "bridge", "--yes", "--json"]);
    assert!(well && answer["waiting"] == json!([]) && item()["version"] == "1.1", "{answer}");

    assert_eq!(mint(folder, &["plugins", "remove", "bridge", "--json"]), (json!({ "error": "pass --yes to confirm" }), false));
    let (answer, well) = mint(folder, &["plugins", "remove", "bridge", "--yes", "--json"]);
    assert!(well && answer["lines"][0] == "Removed bridge." && item()["kind"] == "offered", "{answer}");
    assert!(!mint(folder, &["plugins", "remove", "bridge", "--yes", "--json"]).1);
    assert!(mint(folder, &["source", "remove", "Ada's", "--json"]).1);
}
