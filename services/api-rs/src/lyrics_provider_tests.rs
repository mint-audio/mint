use super::*;
use std::sync::Mutex;

fn query() -> LyricsQuery {
    LyricsQuery {
        video_id: Some("abcdefghijk".into()),
        title: "Fixture Song (Remastered 2011)".into(),
        artist: "Fixture Band feat. Guest".into(),
        album: Some("Fixture Album".into()),
        duration_sec: Some(200),
        catalog: Some("Demo".into()),
    }
}

const LRC: &str = "[00:01.00]Line one\n[00:04.50]Line two";

struct Fake {
    name: &'static str,
    result: Result<Option<ProviderLyrics>, ProviderFailed>,
    delay: Duration,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl LyricsProvider for Fake {
    fn name(&self) -> &'static str {
        self.name
    }

    fn lookup<'a>(
        &'a self,
        _: &'a LyricsQuery,
    ) -> BoxFuture<'a, Result<Option<ProviderLyrics>, ProviderFailed>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(self.name);
            tokio::time::sleep(self.delay).await;
            self.result.clone()
        })
    }
}

fn found(source: &str, synced: bool) -> Option<ProviderLyrics> {
    Some(ProviderLyrics {
        plain: Some(format!("{source} plain")),
        synced_lrc: synced.then(|| LRC.to_owned()),
        source: source.to_owned(),
        ..ProviderLyrics::default()
    })
}

type Spec = (
    &'static str,
    Result<Option<ProviderLyrics>, ProviderFailed>,
    u64,
);

async fn run(specs: Vec<Spec>) -> (ChainOutcome, Vec<&'static str>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let providers = specs
        .into_iter()
        .map(|(name, result, delay)| {
            Box::new(Fake {
                name,
                result,
                delay: Duration::from_millis(delay),
                calls: calls.clone(),
            }) as Box<dyn LyricsProvider>
        })
        .collect::<Vec<_>>();
    let outcome = run_chain(
        &providers,
        &query(),
        Instant::now() + Duration::from_millis(300),
        Duration::from_millis(100),
    )
    .await;
    let calls = calls.lock().unwrap().clone();
    (outcome, calls)
}

#[tokio::test]
async fn chain_prefers_first_synced_and_stops_early() {
    let (outcome, calls) = run(vec![
        ("yt", Ok(found("Demo", false)), 0),
        ("fails", Err(ProviderFailed), 0),
        ("lrclib", Ok(found("LRCLIB", true)), 0),
        ("never", Ok(found("Later", true)), 0),
    ])
    .await;
    assert_eq!(calls, ["yt", "fails", "lrclib"]);
    assert_eq!(outcome, ChainOutcome::Found(found("LRCLIB", true).unwrap()));
}

#[tokio::test]
async fn chain_falls_back_to_first_plain_and_survives_failures() {
    let (outcome, calls) = run(vec![
        ("slow", Ok(found("Slow", true)), 250),
        ("none", Ok(None), 0),
        ("plain-a", Ok(found("A", false)), 0),
        ("plain-b", Ok(found("B", false)), 0),
    ])
    .await;
    assert_eq!(calls, ["slow", "none", "plain-a", "plain-b"]);
    assert_eq!(outcome, ChainOutcome::Found(found("A", false).unwrap()));
}

#[tokio::test]
async fn chain_distinguishes_not_found_from_failure_and_respects_deadline() {
    let (outcome, _) = run(vec![("a", Ok(None), 0), ("b", Ok(None), 0)]).await;
    assert_eq!(outcome, ChainOutcome::NotFound);
    let (outcome, _) = run(vec![("a", Ok(None), 0), ("b", Err(ProviderFailed), 0)]).await;
    assert_eq!(outcome, ChainOutcome::Failed);
    // Three 100 ms timeouts exceed the 300 ms total deadline before the fourth provider.
    let (outcome, calls) = run(vec![
        ("t1", Ok(None), 500),
        ("t2", Ok(None), 500),
        ("t3", Ok(None), 500),
        ("t4", Ok(found("Late", true)), 0),
    ])
    .await;
    assert_eq!(outcome, ChainOutcome::Failed);
    assert!(!calls.contains(&"t4"));
}

#[test]
fn chain_configuration() {
    use ProviderKind::*;
    assert_eq!(parse_chain(None, None, None), [Catalog, Lrclib, LyricsOvh]);
    assert_eq!(parse_chain(Some("off"), None, Some("abcdef123456")), []);
    assert_eq!(
        parse_chain(Some("on"), Some(" lrclib, bogus ,musixmatch,lrclib"), None),
        [Lrclib]
    );
    assert_eq!(
        parse_chain(None, Some("musixmatch,ytmusic"), Some("abcdef123456")),
        [Musixmatch, Catalog]
    );
    assert_eq!(parse_chain(None, Some("catalog,lrclib,ytmusic"), None), [Catalog, Lrclib]);
}

#[test]
fn ytmusic_catalog_responses() {
    let body = json!({"source":"ytmusic","video_id":"abcdefghijk",
        "lyrics":{"plain":"One\nTwo","synced_lrc":null,"attribution":"LyricFind"}});
    let found = parse_catalog(200, body.to_string().as_bytes(), "abcdefghijk", Some("Demo"))
        .unwrap()
        .unwrap();
    assert_eq!(found.plain.as_deref(), Some("One\nTwo"));
    assert_eq!(found.source, "Demo · LyricFind");
    let unnamed = parse_catalog(200, body.to_string().as_bytes(), "abcdefghijk", None)
        .unwrap()
        .unwrap();
    assert_eq!(unnamed.source, "LyricFind");
    let bare = json!({"source":"ytmusic","video_id":"abcdefghijk","lyrics":{"plain":"One"}});
    let named = parse_catalog(200, bare.to_string().as_bytes(), "abcdefghijk", Some("Demo"));
    assert_eq!(named.unwrap().unwrap().source, "Demo");
    let neither = parse_catalog(200, bare.to_string().as_bytes(), "abcdefghijk", None);
    assert_eq!(neither.unwrap().unwrap().source, "Found by a plugin");
    let none = json!({"source":"ytmusic","video_id":"abcdefghijk","lyrics":null});
    assert_eq!(
        parse_catalog(200, none.to_string().as_bytes(), "abcdefghijk", Some("Demo")),
        Ok(None)
    );
    let disabled = json!({"code":"ytmusic_disabled","error":"disabled"});
    assert_eq!(
        parse_catalog(503, disabled.to_string().as_bytes(), "abcdefghijk", Some("Demo")),
        Ok(None)
    );
    assert_eq!(
        parse_catalog(200, body.to_string().as_bytes(), "otherotherx", Some("Demo")),
        Err(ProviderFailed)
    );
    assert_eq!(
        parse_catalog(429, br#"{"code":"ytmusic_deferred"}"#, "abcdefghijk", Some("Demo")),
        Err(ProviderFailed)
    );
}

fn lrclib(name: &str, artist: &str, duration: f64, synced: bool) -> Value {
    json!({"id":1,"trackName":name,"artistName":artist,"albumName":"Fixture Album",
        "duration":duration,"instrumental":false,"plainLyrics":"Line one\nLine two",
        "syncedLyrics": if synced { Value::from(LRC) } else { Value::Null }})
}

#[test]
fn lrclib_get_requires_duration_within_three_seconds() {
    let hit = lrclib("Fixture Song", "Fixture Band", 202.9, true).to_string();
    let found = parse_lrclib_get(hit.as_bytes(), 200).unwrap();
    assert_eq!(found.synced_lrc.as_deref(), Some(LRC));
    assert_eq!(found.source, "LRCLIB");
    let far = lrclib("Fixture Song", "Fixture Band", 203.5, true).to_string();
    assert_eq!(parse_lrclib_get(far.as_bytes(), 200), None);
    let bad_lrc = json!({"trackName":"x","artistName":"y","duration":200.0,
        "plainLyrics":null,"syncedLyrics":"not timed"})
    .to_string();
    assert_eq!(parse_lrclib_get(bad_lrc.as_bytes(), 200), None);
}

#[test]
fn lrclib_search_matches_names_and_prefers_synced() {
    let body = json!([
        lrclib("Fixture Song", "Fixture Band", 260.0, true),
        lrclib("Other Song", "Fixture Band", 200.0, true),
        lrclib("Fixture Song", "Someone Else", 200.0, true),
        lrclib("Fixture Song - Live", "Fixture Band", 199.0, false),
        lrclib("fixture song", "Fixture Band, Guest", 201.0, true),
    ])
    .to_string();
    let found = parse_lrclib_search(body.as_bytes(), &query()).unwrap();
    assert!(found.synced());
    let none = json!([lrclib("Fixture Song", "Fixture Band", 210.0, true)]).to_string();
    assert_eq!(parse_lrclib_search(none.as_bytes(), &query()), None);
    let unknown_duration = LyricsQuery {
        duration_sec: None,
        ..query()
    };
    assert_eq!(
        parse_lrclib_search(body.as_bytes(), &unknown_duration),
        None
    );
}

#[test]
fn lyrics_ovh_is_plain_only() {
    let found = parse_lyrics_ovh(
        200,
        json!({"lyrics":"Paroles de la chanson Fixture par Band\r\nLine one\r\nLine two"})
            .to_string()
            .as_bytes(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(found.plain.as_deref(), Some("Line one\nLine two"));
    assert_eq!(
        (found.synced_lrc, found.source.as_str()),
        (None, "Lyrics.ovh")
    );
    assert_eq!(
        parse_lyrics_ovh(404, br#"{"error":"No lyrics found"}"#),
        Ok(None)
    );
    assert_eq!(parse_lyrics_ovh(200, br#"{"lyrics":"  "}"#), Ok(None));
    assert_eq!(parse_lyrics_ovh(502, b"bad gateway"), Err(ProviderFailed));
}

#[test]
fn musixmatch_keeps_required_attribution() {
    let body = json!({"message":{"header":{"status_code":200},"body":{"lyrics":{
        "lyrics_body":"Line one\nLine two\n...\n\n******* This Lyrics is NOT for Commercial use *******",
        "lyrics_copyright":"Lyrics powered by www.musixmatch.com.",
        "pixel_tracking_url":"https://tracking.musixmatch.com/t1.0/fixture",
        "instrumental":0}}}});
    let found = parse_musixmatch(body.to_string().as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(found.source, "Musixmatch");
    assert_eq!(
        found.copyright.as_deref(),
        Some("Lyrics powered by www.musixmatch.com.")
    );
    assert_eq!(
        found.tracking_url.as_deref(),
        Some("https://tracking.musixmatch.com/t1.0/fixture")
    );
    let foreign = json!({"message":{"header":{"status_code":200},"body":{"lyrics":{
        "lyrics_body":"x","pixel_tracking_url":"https://evil.example/p"}}}});
    assert_eq!(
        parse_musixmatch(foreign.to_string().as_bytes())
            .unwrap()
            .unwrap()
            .tracking_url,
        None
    );
    let missing = json!({"message":{"header":{"status_code":404},"body":[]}});
    assert_eq!(parse_musixmatch(missing.to_string().as_bytes()), Ok(None));
    let unauthorized = json!({"message":{"header":{"status_code":401},"body":[]}});
    assert_eq!(
        parse_musixmatch(unauthorized.to_string().as_bytes()),
        Err(ProviderFailed)
    );
}

#[test]
fn outcome_payloads_stay_client_compatible() {
    let yt = ChainOutcome::Found(ProviderLyrics {
        plain: Some("One".into()),
        source: "Demo · LyricFind".into(),
        ..ProviderLyrics::default()
    });
    let body = outcome_payload(&yt, -200, false);
    assert_eq!(
        body,
        json!({"lyrics":{"instrumental":false,"plainLyrics":"One","syncedLyrics":null},
            "source":"Demo · LyricFind","offsetMs":-200,"admin":false})
    );
    let lrclib = ChainOutcome::Found(found("LRCLIB", true).unwrap());
    assert_eq!(
        outcome_payload(&lrclib, 0, true)["lyrics"]["source"],
        "LRCLIB"
    );
    let none = outcome_payload(&ChainOutcome::NotFound, 0, false);
    assert_eq!(none["warnings"], json!(["No lyrics found for this song."]));
    assert_eq!(none["lyrics"], Value::Null);
    let cached: ChainOutcome =
        serde_json::from_str(&serde_json::to_string(&lrclib).unwrap()).unwrap();
    assert_eq!(cached, lrclib);
}

/// Live smoke: `cargo test lyrics_provider::tests::live -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "contacts LRCLIB and Lyrics.ovh"]
async fn live_public_providers() {
    let http = http_client().unwrap();
    let query = LyricsQuery {
        video_id: None,
        title: "Never Gonna Give You Up".into(),
        artist: "Rick Astley".into(),
        album: Some("Whenever You Need Somebody".into()),
        duration_sec: Some(213),
        catalog: None,
    };
    let lrclib = Lrclib { http: http.clone() }
        .lookup(&query)
        .await
        .unwrap()
        .unwrap();
    println!(
        "lrclib synced={} lines={}",
        lrclib.synced(),
        lrclib.synced_lrc.as_deref().unwrap_or("").lines().count()
    );
    assert!(lrclib.synced());
    match (LyricsOvh { http }).lookup(&query).await {
        Ok(Some(found)) => println!(
            "lyricsovh lines={}",
            found.plain.unwrap_or_default().lines().count()
        ),
        other => println!("lyricsovh unavailable: {other:?}"),
    }
}
