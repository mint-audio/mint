//! Versions, end to end: a real database, Mint's own web server, and stand-in plugins that serve real files made by
//! ffmpeg. Quick sends MP3 320 at once, Vault sends real FLAC slowly, and Shiny says lossless but sends an MP3 made into
//! FLAC.
use super::*;
use axum::response::IntoResponse;

#[derive(Clone)]
struct Tune { id: &'static str, title: &'static str, quality: &'static str, audio: Arc<Vec<u8>> }

const MP3_320: &str = r#"{"codec":"mp3","lossless":false,"bitrate":320}"#;
const MP3_128: &str = r#"{"codec":"mp3","lossless":false,"bitrate":128}"#;
const TITLES: [&str; 5] = ["Night Bus", "Small Hours", "Paper Moon", "Last Tram", "Blue Hour"];

struct Files { mp3_320: Arc<Vec<u8>>, flac: Arc<Vec<u8>>, remade: Arc<Vec<u8>> }

impl Files {
    fn new(scratch: &Folder) -> Self {
        // In stereo, as usual: an MP3 of 128 kbit/s cuts off at about 17 kHz. (In mono it keeps nearly everything.)
        noise(scratch, "c.mp3", &["-ac", "2", "-b:a", "128k"]);
        // An MP3 made into FLAC: lossless by its name only.
        let remade = scratch.join("remade.flac");
        let done = std::process::Command::new(std::env::var("FFMPEG_PATH").unwrap_or("/usr/bin/ffmpeg".into()))
            .args(["-nostdin", "-v", "error", "-y", "-i"]).arg(scratch.join("c.mp3")).args(["-sample_fmt", "s16"]).arg(&remade).status().unwrap();
        assert!(done.success());
        Self {
            mp3_320: Arc::new(noise(scratch, "a320.mp3", &["-b:a", "320k"])),
            flac: Arc::new(noise(scratch, "real.flac", &["-sample_fmt", "s16"])), remade: Arc::new(std::fs::read(remade).unwrap()),
        }
    }
}

fn tunes(audio: &Arc<Vec<u8>>, quality: &'static str) -> Vec<Tune> {
    ["t1", "t2", "t3", "t4", "t5"].into_iter().zip(TITLES).map(|(id, title)| Tune { id, title, quality, audio: audio.clone() }).collect()
}

/// What a source with these songs has at an address. Every search finds all of them; Mint picks the right one.
fn told(id: &str, name: &str, tunes: &[Tune], path: &str) -> Told {
    let quality = |tune: &Tune| serde_json::from_str::<Value>(tune.quality).unwrap_or_default();
    let tune = |prefix: &str| tunes.iter().find(|tune| path.strip_prefix(prefix).map(|rest| rest.trim_end_matches(".json")) == Some(tune.id));
    match path {
        "manifest.json" => Told::Json(json!({"id": id, "name": name, "version": "1", "resources": ["catalog", "stream"],
            "catalogs": [{"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]})),
        path if path.starts_with("catalog/song/find/") => Told::Json(json!({"metas": tunes.iter().map(|tune| json!({"id": tune.id, "type": "song", "name": tune.title,
            "artist": "Paper Lanterns", "album": "Late Lines", "duration": SECONDS, "quality": quality(tune)})).collect::<Vec<_>>()})),
        path if path.starts_with("stream/song/") => match tune("stream/song/") {
            Some(tune) => Told::Json(json!({"streams": [{"url": format!("audio/{}", tune.id), "quality": quality(tune)}]})),
            None => Told::Missing,
        },
        path if path.starts_with("audio/") => match tune("audio/") {
            Some(tune) => Told::File(if tune.quality.contains("flac") { "audio/flac" } else { "audio/mpeg" }, tune.audio.to_vec()),
            None => Told::Missing,
        },
        _ => Told::Missing,
    }
}

async fn program(id: &'static str, name: &'static str, tunes: Vec<Tune>, slow: Option<Duration>) -> Fake {
    let fake = Fake::catalog(id, name).await;
    fake.on_catalog(move |path| told(id, name, &tunes, path));
    if let Some(slow) = slow { fake.before(move |_| tokio::time::sleep(slow)); }
    fake
}

/// The same as a plugin on the web, which an administrator adds by its address.
async fn on_the_web(id: &'static str, name: &'static str, tunes: Vec<Tune>, slow: Duration, files: Arc<std::sync::atomic::AtomicUsize>) -> Result<(u16, tokio::task::JoinHandle<()>)> {
    use axum::{extract::Path as At, routing::get, Router};
    let answer = move |At(path): At<String>| {
        let (tunes, files) = (tunes.clone(), files.clone());
        async move {
            tokio::time::sleep(slow).await;
            if path.starts_with("audio/") { files.fetch_add(1, Ordering::Relaxed); }
            told(id, name, &tunes, &path).into_response()
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let app = Router::new().route("/{*path}", get(answer));
    Ok((port, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })))
}

impl World {
    /// Devices play these songs right now, as their heartbeats say.
    async fn listens(&self, tracks: &[Uuid]) -> Result<()> {
        sqlx::query("INSERT INTO connected_devices(user_id,token_hash,name,state,heard_at) SELECT $1,'listens-'||track,'Phone',jsonb_build_object('playing',true,'trackId',track),now() FROM unnest($2::uuid[]) track").bind(uuid(1)).bind(tracks).execute(&self.db).await?;
        Ok(())
    }

    /// They stopped a while ago, and still show the songs.
    async fn silence(&self) -> Result<()> {
        sqlx::query("UPDATE connected_devices SET heard_at=now()-interval '2 minutes'").execute(&self.db).await?;
        Ok(())
    }

    /// A member adds one song of one source; it is saved at once.
    async fn add_song(&self, user: u128, source: &str, title: &str) -> Result<Uuid> {
        let plugin = plugins::supply::all(&self.state).await.into_iter().find(|plugin| plugin.key() == source).context("the source")?;
        let words = title.replace(' ', "%20");
        let (_, found) = ask(self.port, Some("ada"), "GET", &format!("/api/plugins/search?q={words}&kind=song"), None).await?;
        let row = found["results"].as_array().context("results")?.iter()
            .find(|row| row["origin"]["from"] == plugin.name() && row.to_string().contains(&format!("\"{title}\""))).with_context(|| format!("{title} in {found}"))?;
        let picked = songs::find(&self.state, row["provider_id"].as_str().unwrap_or_default()).await?.context("the song")?;
        let mut tx = self.db.begin().await?;
        let accepted = songs::admit(&mut tx, uuid(user), &picked).await.map_err(|_| anyhow::anyhow!("refused"))?;
        tx.commit().await?;
        songs::run_now(&self.state, accepted.track_id).await;
        let (stage, codec, _) = self.file(accepted.track_id).await?;
        ensure!(stage == "ready", "{title}: {stage} {codec:?}");
        Ok(accepted.track_id)
    }

    /// What plays for a member: the file the song points at, as it is on disk. (Mint's media service, which streams
    /// it, doesn't run in tests.)
    async fn plays(&self, track: Uuid) -> Result<(u16, String, Vec<u8>)> {
        let (_, codec, path) = self.file(track).await?;
        let path = path.context("a file")?;
        let body = std::fs::read(&path).with_context(|| format!("{path} is missing"))?;
        Ok((200, codec.unwrap_or_default(), body.into_iter().take(4096).collect()))
    }

    /// The latest request about each song: its state, its plugin and whether it belongs to a run.
    async fn asks(&self) -> Result<Vec<(Uuid, String, Option<String>, bool)>> {
        Ok(sqlx::query_as("SELECT track_id,state,source,server FROM better_asks ORDER BY track_id").fetch_all(&self.db).await?)
    }

    async fn state_of(&self, track: Uuid) -> Result<Option<String>> {
        Ok(self.asks().await?.into_iter().find(|(one, ..)| *one == track).map(|(_, state, ..)| state))
    }

    /// What the song's Versions sheet shows at once.
    async fn glance(&self, who: &str, track: Uuid) -> Result<Value> {
        let (status, sheet) = ask(self.port, Some(who), "GET", &format!("/api/sources/songs/{track}/versions"), None).await?;
        ensure!(status == 200, "{status} {sheet}");
        Ok(sheet)
    }

    /// The same once every plugin has answered, as the apps ask again until then.
    async fn sheet(&self, who: &str, track: Uuid) -> Result<Value> {
        for _ in 0..100 {
            let sheet = self.glance(who, track).await?;
            if sheet["askingDone"] == true { return Ok(sheet); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::bail!("the plugins never answered")
    }

    async fn pick(&self, who: &str, track: Uuid, source: &str) -> Result<(u16, Value)> {
        ask(self.port, Some(who), "POST", &format!("/api/sources/songs/{track}/versions"), Some(json!({"source": source}))).await
    }

    async fn table(&self) -> Result<Value> {
        let (status, table) = ask(self.port, Some("root"), "GET", "/api/admin/sources/versions", None).await?;
        ensure!(status == 200, "{status} {table}");
        Ok(table)
    }

    /// Starts ("POST") or stops ("DELETE") a plugin's run.
    async fn run(&self, who: &str, method: &str, source: &str) -> Result<(u16, Value)> {
        ask(self.port, Some(who), method, "/api/admin/sources/versions", Some(json!({"source": source}))).await
    }

    async fn works(&self) -> Result<()> { while better::one(&self.state).await? {} Ok(()) }

    async fn codec(&self, track: Uuid) -> Result<Option<String>> { Ok(self.file(track).await?.1) }

    /// Open notices in Health.
    async fn notices(&self) -> Result<Vec<Value>> {
        let (status, health) = ask(self.port, Some("root"), "GET", "/api/admin/health", None).await?;
        ensure!(status == 200, "{status} {health}");
        Ok(health["issues"].as_array().context("issues")?.iter().filter(|issue| issue["kind"] == "notice" && issue["status"] == "open").cloned().collect())
    }

    /// A song that nobody looked at, with a file that isn't there.
    async fn bare_song(&self, n: u32, codec: &str, bytes: i64, own: bool) -> Result<Uuid> {
        Ok(sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,album,duration_sec,stage,source,codec,bytes,file_path,existing_file_path,youtube_video_id) \
             VALUES($1,'Paper Lanterns','Bare',200,'ready','cobalt',$2,$3,$4,CASE WHEN $5 THEN $4 END,$6) RETURNING id",
        ).bind(format!("Bare {n}")).bind(codec).bind(bytes).bind(format!("/nowhere/{n}")).bind(own).bind(format!("video{n:05}")).fetch_one(&self.db).await?)
    }

    /// Files in Mint's folder of songs.
    fn files_kept(&self) -> Result<usize> { Ok(std::fs::read_dir(&self.folder)?.count()) }

    /// As if a source had sent songs quickly before, none of them lossless yet.
    async fn quick_before(&self, source: &str, saved: i32) -> Result<()> {
        sqlx::query("INSERT INTO source_days(day,source,asked,had,tried,saved,start_ms,fetch_ms,bytes,seconds,lossless,overstated) VALUES(current_date-1,$1,$2,$2,$2,$2,200*$2,500*$2,8000000*$2,200*$2,0,0)")
            .bind(source).bind(saved).execute(&self.db).await?;
        Ok(())
    }
}

fn is_flac(body: &[u8]) -> bool { body.windows(4).take(64).any(|four| four == b"fLaC") }

async fn until(what: &str, most: Duration, check: impl AsyncFn() -> Result<bool>) -> Result<()> {
    let begun = std::time::Instant::now();
    while begun.elapsed() < most {
        if check().await? { return Ok(()); }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    anyhow::bail!("waited {most:?} in vain: {what}")
}


/// The row of a plugin in a sheet or a table.
fn row<'a>(body: &'a Value, source: &str) -> &'a Value {
    let rows = body["versions"].as_array().or_else(|| body["rows"].as_array());
    rows.and_then(|rows| rows.iter().find(|row| row["source"] == source)).unwrap_or(&Value::Null)
}

fn order(body: &Value) -> Vec<&str> { body["versions"].as_array().into_iter().flatten().filter_map(|row| row["source"].as_str()).collect() }

/// Quick, Vault and Shiny, with the songs saved from Quick first, and the figures that each earned before.
struct Shops { quick: Fake, vault: Fake, shiny: Fake, world: World, songs: Vec<Uuid>, _dir: Scratch }

async fn shops(songs: usize) -> Result<Shops> {
    let dir = tempfolder()?;
    let files = Files::new(&dir.0);
    let quick = program("quick", "Quick", tunes(&files.mp3_320, MP3_320), None).await;
    let vault = program("vault", "Vault", tunes(&files.flac, FLAC), Some(Duration::from_millis(400))).await;
    let shiny = program("shiny", "Shiny", tunes(&files.remade, FLAC), None).await;
    let world = world(&[&quick, &vault, &shiny]).await?;
    world.set(json!({"on": {"program:vault": false, "program:shiny": false}})).await?;
    let mut kept = Vec::new();
    for title in &TITLES[..songs] { kept.push(world.add_song(1, "program:quick", title).await?); }
    world.set(json!({"on": {"program:vault": true, "program:shiny": true}})).await?;
    world.quick_before("program:quick", 12).await?;
    world.proof("program:vault", 9_000, 212, 212, 0).await?;
    world.proof("program:shiny", 100, 10, 0, 6).await?;
    Ok(Shops { quick, vault, shiny, world, songs: kept, _dir: dir })
}

/// What a song's sheet shows of each plugin, and what a member and an administrator may pick.
#[tokio::test]
async fn the_sheet_shows_each_plugins_version_and_one_is_used() -> Result<()> {
    let Shops { quick, vault, shiny, world, songs, _dir } = shops(1).await?;
    let song = songs[0];
    // At once, with what Mint knows: the copy that plays, while the others are asked.
    let sheet = world.glance("ada", song).await?;
    ensure!(sheet["own"] == false && sheet["askingDone"] == false && sheet["pick"].is_null() && sheet["playing"]["source"] == "program:quick", "{sheet}");
    ensure!(row(&sheet, "program:quick")["state"] == "playing" && row(&sheet, "program:vault")["state"] == "asking" && row(&sheet, "program:vault")["canUse"] == false, "{sheet}");
    let sheet = world.sheet("ada", song).await?;
    println!("sheet: {sheet}");
    // The one that plays first, then the best; the one caught last.
    ensure!(order(&sheet) == ["program:quick", "program:vault", "program:shiny"], "{sheet}");
    let playing = &sheet["playing"];
    ensure!(playing["name"] == "Quick" && playing["level"] == "high" && playing["format"].as_str().is_some_and(|format| format.starts_with("MP3 ")), "{sheet}");
    let plays = row(&sheet, "program:quick");
    ensure!(plays["state"] == "playing" && plays["canUse"] == false && plays["best"] == false && plays["proven"] == 13, "{sheet}");
    ensure!(*row(&sheet, "program:vault") == json!({"source": "program:vault", "name": "Vault", "level": "lossless", "format": "FLAC 16-bit", "proven": 212, "wait": 10,
        "state": "available", "canUse": true, "best": true, "note": null}), "{sheet}");
    let caught = row(&sheet, "program:shiny");
    ensure!(caught["state"] == "distrusted" && caught["level"] == "lossless" && caught["canUse"] == false && caught["best"] == false
        && caught["note"] == "Says lossless, but its files weren’t. Mint won’t pick it.", "{sheet}");
    // Nobody can pick the one caught, not even an administrator, nor one that isn't there.
    for who in ["ada", "root"] {
        ensure!(world.pick(who, song, "program:shiny").await?.0 == 403 && world.pick(who, song, "program:other").await?.0 == 404 && world.pick(who, song, "program:quick").await?.0 == 409);
    }
    ensure!(ask(world.port, None, "GET", &format!("/api/sources/songs/{song}/versions"), None).await?.0 == 401);
    ensure!(world.pick("ada", uuid(99), "program:vault").await?.0 == 404 && world.pick("ada", song, "").await?.0 == 400);

    // Ada uses Vault's. Nothing is fetched on the request itself; the old copy plays meanwhile.
    let (status, body) = world.pick("ada", song, "program:vault").await?;
    ensure!(status == 202 && body == json!({"pick": {"source": "program:vault", "state": "waiting", "why": null}}), "{status} {body}");
    let sheet = world.sheet("ada", song).await?;
    ensure!(sheet["pick"]["state"] == "waiting" && row(&sheet, "program:vault")["state"] == "getting" && vault.count("file") == 0, "{sheet}");
    ensure!(world.pick("ada", song, "program:vault").await?.0 == 202, "pressing it twice is the same");
    let working = tokio::spawn({ let state = world.state.clone(); async move { better::one(&state).await } });
    until("the worker to begin", Duration::from_secs(5), async || Ok(world.state_of(song).await?.as_deref() == Some("working"))).await?;
    let sheet = world.glance("root", song).await?;
    ensure!(sheet["pick"]["state"] == "working" && row(&sheet, "program:vault")["state"] == "getting", "{sheet}");
    ensure!(!is_flac(&world.plays(song).await?.2), "the MP3 plays meanwhile");
    ensure!(working.await?? && is_flac(&world.plays(song).await?.2) && world.files_kept()? == 1);
    let sheet = world.sheet("ada", song).await?;
    println!("after: {sheet}");
    ensure!(sheet["playing"]["source"] == "program:vault" && sheet["playing"]["level"] == "lossless" && sheet["playing"]["format"] == "FLAC 16-bit", "{sheet}");
    ensure!(sheet["pick"]["state"] == "done" && sheet["pick"]["why"] == "Picked in Versions: Vault had a proven lossless copy.", "{sheet}");
    // It is the same song, and only Vault was asked for a file.
    ensure!(order(&sheet)[0] == "program:vault" && vault.count("file") == 1 && shiny.count("file") == 0 && quick.count("file") == 1);

    // Back to the smaller one: not for a member, but for an administrator.
    let smaller = row(&sheet, "program:quick");
    ensure!(smaller["state"] == "available" && smaller["canUse"] == false && smaller["note"] == "Not as good as the copy that plays.", "{sheet}");
    let (status, body) = world.pick("ada", song, "program:quick").await?;
    ensure!(status == 403 && body["error"] == "Not as good as the copy that plays.", "{status} {body}");
    let theirs = world.sheet("root", song).await?;
    ensure!(row(&theirs, "program:quick")["canUse"] == true && row(&theirs, "program:quick")["best"] == false, "{theirs}");
    ensure!(world.pick("root", song, "program:quick").await?.0 == 202);
    ensure!(better::one(&world.state).await? && world.codec(song).await?.as_deref() == Some("mp3") && world.files_kept()? == 1, "{:?}", world.asks().await?);

    // That is final: neither the monthly look, nor a member who wants the best, nor a run puts Vault's copy back.
    ensure!(sqlx::query_as::<_, (i32, bool)>("SELECT replaced,look_again_at IS NULL FROM song_choices").fetch_one(&world.db).await? == (MOST_REPLACED, true));
    sqlx::query("UPDATE users SET source_mode='best'").execute(&world.db).await?;
    let mut tx = world.db.begin().await?;
    asked_again(&mut tx, song, uuid(1)).await?;
    tx.commit().await?;
    world.set(json!({"whenAdded": "auto"})).await?;
    ensure!(!later::one(&world.state).await? && row(&world.table().await?, "program:vault")["better"] == 0);
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 0 && world.codec(song).await?.as_deref() == Some("mp3"));
    Ok(())
}

/// A file that isn't what its plugin said never takes the place of the old one, and costs the plugin its claim.
#[tokio::test]
async fn a_copy_that_isnt_as_good_as_it_said_changes_nothing() -> Result<()> {
    let Shops { shiny, vault, world, songs, _dir, quick: _quick } = shops(2).await?;
    // Shiny is new: nobody has caught it yet, and it isn't proven either.
    sqlx::query("DELETE FROM source_days WHERE source='program:shiny'").execute(&world.db).await?;
    let sheet = world.sheet("ada", songs[0]).await?;
    ensure!(row(&sheet, "program:shiny")["canUse"] == true && row(&sheet, "program:shiny")["proven"] == 0 && row(&sheet, "program:shiny")["best"] == false && row(&sheet, "program:vault")["best"] == true, "{sheet}");
    let old = world.file(songs[0]).await?.2;
    ensure!(world.pick("ada", songs[0], "program:shiny").await?.0 == 202 && better::one(&world.state).await?);
    let sheet = world.sheet("ada", songs[0]).await?;
    ensure!(shiny.count("file") == 1 && world.file(songs[0]).await?.2 == old && world.files_kept()? == 2, "{sheet}");
    ensure!(sheet["pick"]["state"] == "nothing" && sheet["pick"]["why"] == "The copy from Shiny wasn’t really as good once it arrived, so Mint kept this one.", "{sheet}");
    ensure!(world.day("program:shiny").await?.4 == 1);
    for song in &songs {
        let sheet = world.sheet("ada", *song).await?;
        ensure!(row(&sheet, "program:shiny")["state"] == "distrusted" && world.pick("root", *song, "program:shiny").await?.0 == 403, "{sheet}");
    }
    // One that fails says so, and may be tried again.
    vault.on_catalog(|path| if path.starts_with("audio/") { Told::Missing } else { told("vault", "Vault", &tunes(&Arc::new(Vec::new()), FLAC), path) });
    ensure!(world.pick("ada", songs[1], "program:vault").await?.0 == 202 && better::one(&world.state).await?);
    let sheet = world.sheet("ada", songs[1]).await?;
    let vaults = row(&sheet, "program:vault");
    ensure!(sheet["pick"]["state"] == "failed" && vaults["state"] == "available" && vaults["canUse"] == true && vaults["note"] == sheet["pick"]["why"], "{sheet}");
    ensure!(world.codec(songs[1]).await?.as_deref() == Some("mp3"));
    Ok(())
}

/// That somebody has just played the song holds nothing up, nor does a download of another one.
#[tokio::test]
async fn a_pick_waits_for_nothing_but_its_own_song() -> Result<()> {
    let Shops { vault, world, songs, _dir, quick: _quick, shiny: _shiny } = shops(1).await?;
    let song = songs[0];
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms) VALUES($1,$2,1000)").bind(uuid(1)).bind(song).execute(&world.db).await?;
    ensure!(world.pick("ada", song, "program:vault").await?.0 == 202);
    let waiting: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,source,catalog_song_key) VALUES('Soon','Paper Lanterns','queued','cobalt','plugin:soon') RETURNING id").fetch_one(&world.db).await?;
    let sheet = world.sheet("ada", song).await?;
    ensure!(row(&sheet, "program:vault")["state"] == "getting" && row(&sheet, "program:vault")["note"].is_null(), "{sheet}");
    // Only what the server does by itself lets downloads and listeners go first.
    sqlx::query("UPDATE better_asks SET server=true").execute(&world.db).await?;
    ensure!(!better::one(&world.state).await?);
    sqlx::query("DELETE FROM tracks WHERE id=$1").bind(waiting).execute(&world.db).await?;
    world.listens(&[song]).await?;
    ensure!(!better::one(&world.state).await? && vault.count("file") == 0);
    world.silence().await?;
    sqlx::query("UPDATE better_asks SET server=false").execute(&world.db).await?;
    // The pick is shown also while its plugin is switched off.
    world.set(json!({"on": {"program:vault": false}})).await?;
    let sheet = world.sheet("ada", song).await?;
    ensure!(row(&sheet, "program:vault")["state"] == "getting" && row(&sheet, "program:vault")["name"] == "Vault" && row(&sheet, "program:vault")["canUse"] == false, "{sheet}");
    world.set(json!({"on": {"program:vault": true}})).await?;
    // Nor while another copy of it is being put in place: it waits again, and nothing is fetched.
    {
        let _held = later::hold(&song.to_string());
        ensure!(!better::one(&world.state).await? && vault.count("file") == 0, "and nothing else waits behind it");
        let sheet = world.sheet("ada", song).await?;
        ensure!(sheet["pick"] == json!({"source": "program:vault", "state": "waiting", "why": null}), "{sheet}");
    }
    // One left working, as when what came of it couldn't be written down, begins again after a while.
    sqlx::query("UPDATE better_asks SET state='working',at=now()-interval '4 hours'").execute(&world.db).await?;
    ensure!(better::one(&world.state).await? && world.codec(song).await?.as_deref() == Some("flac"));
    Ok(())
}

/// No file changes under a listener, but the new one is fetched meanwhile and takes over the moment the song stops.
#[tokio::test]
async fn a_song_that_plays_right_now_keeps_its_file() -> Result<()> {
    let Shops { vault, world, songs, _dir, quick: _quick, shiny: _shiny } = shops(1).await?;
    let song = songs[0];
    let playing = |on: bool, track: Uuid| json!({"playing": on, "time": 3, "duration": 6, "volume": 50, "trackId": track, "currentIndex": 0, "shuffle": false, "repeat": 0, "queue": [track]});
    sqlx::query("INSERT INTO connected_devices(user_id,token_hash,name,state) VALUES($1,'x','Phone',$2)").bind(uuid(1)).bind(playing(false, song)).execute(&world.db).await?;
    // What the device says, as its heartbeat writes it.
    let says = async |state: Value| sqlx::query(&format!("UPDATE connected_devices SET state=$2,{} WHERE user_id=$1", crate::device_poll::HEARD)).bind(uuid(1)).bind(state).execute(&world.db).await;
    says(playing(true, song)).await?;
    ensure!(world.pick("ada", song, "program:vault").await?.0 == 202);
    let working = tokio::spawn({ let state = world.state.clone(); async move { better::one(&state).await } });
    // It comes at once and lies ready, while the old one plays on.
    until("the new file to be here", Duration::from_secs(10), async || Ok(world.files_kept()? == 2)).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    ensure!(!working.is_finished() && vault.count("file") == 1 && world.codec(song).await?.as_deref() == Some("mp3"));
    let sheet = world.sheet("ada", song).await?;
    ensure!(row(&sheet, "program:vault")["state"] == "waiting" && row(&sheet, "program:vault")["note"] == "Takes over as soon as the song stops playing", "{sheet}");
    // Somebody else who wants the same gets the one that is on its way.
    ensure!(world.pick("root", song, "program:vault").await?.0 == 202 && vault.count("file") == 1);
    // After a short pause it may go on; with another song on that device it takes over.
    says(playing(false, song)).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    ensure!(!working.is_finished());
    says(playing(false, uuid(77))).await?;
    ensure!(working.await?? && world.codec(song).await?.as_deref() == Some("flac") && world.files_kept()? == 1 && vault.count("file") == 1);
    ensure!(world.state_of(song).await?.as_deref() == Some("done"));
    Ok(())
}

/// Many picks come next to each other: one whose song plays holds up no other.
#[tokio::test]
async fn picks_dont_wait_for_each_other() -> Result<()> {
    let Shops { vault: _vault, world, songs, _dir, quick: _quick, shiny: _shiny } = shops(3).await?;
    world.listens(&songs[..1]).await?;
    sqlx::query("UPDATE connected_devices SET heard_at=now()+interval '1 hour'").execute(&world.db).await?;
    for song in &songs { ensure!(world.pick("ada", *song, "program:vault").await?.0 == 202); }
    tokio::spawn(better::run(world.state.clone()));
    for song in &songs[1..] { until("the others", Duration::from_secs(20), async || Ok(world.state_of(*song).await?.as_deref() == Some("done"))).await?; }
    ensure!(world.state_of(songs[0]).await?.as_deref() == Some("working") && world.codec(songs[0]).await?.as_deref() == Some("mp3"));
    world.silence().await?;
    until("the one that played", Duration::from_secs(10), async || Ok(world.codec(songs[0]).await?.as_deref() == Some("flac"))).await?;
    Ok(())
}

/// From now on Vault is there, but every answer is a failure.
fn breaks(fake: &Fake, tunes: Vec<Tune>) {
    fake.on_catalog(move |path| if path != "manifest.json" { Told::Broken } else { told("vault", "Vault", &tunes, path) });
}

/// Only a plugin that says no lacks a song. One that can't be asked or doesn't answer is asked again.
#[tokio::test]
async fn a_plugin_that_doesnt_answer_uses_up_no_run() -> Result<()> {
    let Shops { vault, world, songs, _dir, quick: _quick, shiny: _shiny } = shops(3).await?;
    let flac = tunes(&Files::new(&_dir.0).flac, FLAC);
    let wakes = async || sqlx::query("UPDATE better_runs SET rests_until=NULL").execute(&world.db).await;
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 3);
    // Switched off: the run rests, and no song is given up.
    world.set(json!({"on": {"program:vault": false}})).await?;
    ensure!(better::one(&world.state).await? && !better::one(&world.state).await?, "one look, then it rests");
    let table = world.table().await?;
    let run = &row(&table, "program:vault")["run"];
    ensure!(run["paused"] == "plugin" && run["done"] == 0 && run["of"] == 3 && row(&table, "program:vault")["name"] == "Vault", "it can still be stopped: {table}");
    // Meanwhile the monthly look goes on.
    sqlx::query("UPDATE source_settings SET versions_when_added='auto'").execute(&world.db).await?;
    sqlx::query("UPDATE song_choices SET look_again_at=now()-interval '1 day'").execute(&world.db).await?;
    ensure!(!later::one(&world.state).await?);
    world.set(json!({"on": {"program:vault": true}})).await?;
    // On again, but it fails: each song has three turns, and may be tried again after that.
    breaks(&vault, flac.clone());
    better::added(&world.state).await?;
    for turn in 1..=3 {
        ensure!(better::one(&world.state).await? && !better::one(&world.state).await?);
        let tried: Vec<i16> = sqlx::query_scalar("SELECT tries FROM better_asks ORDER BY tries DESC").fetch_all(&world.db).await?;
        ensure!(tried.iter().sum::<i16>() == turn && tried[0] == 1, "each song in its turn: {tried:?}");
        wakes().await?;
    }
    while better::one(&world.state).await? { wakes().await?; }
    ensure!(world.asks().await?.iter().all(|(_, state, ..)| state == "failed"), "{:?}", world.asks().await?);
    ensure!(row(&world.table().await?, "program:vault")["better"] == 3, "nothing is hidden from it");
    // A member hears that it didn't answer, not that it has no such song.
    ensure!(world.pick("ada", songs[0], "program:vault").await?.0 == 409, "nor can it be picked just then");
    ensure!(better::pick(&world.db, uuid(1), "program:vault", &songs[..1]).await? == Some(1));
    ensure!(better::one(&world.state).await?);
    let sheet = world.sheet("ada", songs[0]).await?;
    ensure!(sheet["pick"]["state"] == "failed" && sheet["pick"]["why"] == "Vault didn’t answer, so Mint kept this copy. Try again later.", "{sheet}");
    // It says that it doesn't have two of them: those aren't asked of it again for a while.
    let one = flac[..1].to_vec();
    vault.on_catalog(move |path| told("vault", "Vault", &one, path));
    for song in &songs { ask::forget(*song, uuid(0)); }
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 3);
    world.works().await?;
    ensure!(world.codec(songs[0]).await?.as_deref() == Some("flac") && world.state_of(songs[1]).await?.as_deref() == Some("nothing") && world.state_of(songs[2]).await?.as_deref() == Some("nothing"));
    ensure!(row(&world.table().await?, "program:vault")["better"] == 0);
    // A plugin that is gone for days ends its run.
    sqlx::query("UPDATE better_asks SET state='waiting',server=true WHERE track_id=$1").bind(songs[2]).execute(&world.db).await?;
    sqlx::query("UPDATE better_runs SET missed_since=now()-interval '4 days'").execute(&world.db).await?;
    world.set(json!({"on": {"program:vault": false}})).await?;
    ensure!(better::one(&world.state).await? && world.state_of(songs[2]).await?.as_deref() == Some("stopped") && row(&world.table().await?, "program:vault").is_null());
    Ok(())
}

/// A song is in line for one plugin at a time. Another plugin's run takes its turn after that.
#[tokio::test]
async fn a_second_run_takes_its_turn_after_the_first() -> Result<()> {
    let dir = tempfolder()?;
    let files = Files::new(&dir.0);
    let quick = program("quick", "Quick", tunes(&files.mp3_320, MP3_320), None).await;
    let vault = program("vault", "Vault", tunes(&files.flac, FLAC)[..1].to_vec(), None).await;
    let attic = program("attic", "Attic", tunes(&files.flac, FLAC), None).await;
    let world = world(&[&quick, &vault, &attic]).await?;
    world.set(json!({"on": {"program:vault": false, "program:attic": false}})).await?;
    let mut songs = Vec::new();
    for title in &TITLES[..3] { songs.push(world.add_song(1, "program:quick", title).await?); }
    world.set(json!({"on": {"program:vault": true, "program:attic": true}})).await?;
    for source in ["program:vault", "program:attic"] { world.proof(source, 500, 50, 50, 0).await?; }
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 3);
    ensure!(row(&world.table().await?, "program:attic")["better"] == 3);
    let (status, body) = world.run("root", "POST", "program:attic").await?;
    let run = &row(&body, "program:attic")["run"];
    ensure!(status == 202 && body["queued"] == 0 && body["later"] == 3 && run["of"] == 3 && run["done"] == 0 && run["paused"] == "turn" && row(&body, "program:attic")["better"] == 0, "{status} {body}");
    // Vault has one of them; Attic gets the others once Vault is done.
    for _ in 0..3 { ensure!(better::one(&world.state).await?); }
    ensure!(vault.count("file") == 1 && attic.count("file") == 0);
    world.works().await?;
    for song in &songs { ensure!(world.codec(*song).await?.as_deref() == Some("flac")); }
    ensure!(attic.count("file") == 2 && row(&world.table().await?, "program:attic")["run"].is_null());
    Ok(())
}

/// What else the sheets and the pages say: songs whose plugin is gone, songs not here yet, and whether there is a choice.
#[tokio::test]
async fn songs_keep_their_versions_when_their_plugin_goes() -> Result<()> {
    let Shops { world, songs, _dir, quick: _quick, vault: _vault, shiny: _shiny } = shops(2).await?;
    let offered = async || -> Result<Value> { Ok(ask(world.port, Some("ada"), "GET", "/api/sources", None).await?.1["versions"].clone()) };
    ensure!(offered().await? == true);
    world.set(json!({"on": {"program:vault": false, "program:shiny": false}})).await?;
    ensure!(offered().await? == false, "every song plays from the only one");
    world.set(json!({"on": {"program:quick": false, "program:vault": true}})).await?;
    ensure!(offered().await? == true, "Vault may do better than one that is off");
    sqlx::query("UPDATE plugins SET enabled=false WHERE key='program:quick'").execute(&world.db).await?;
    let sheet = world.sheet("ada", songs[0]).await?;
    ensure!(sheet["playing"]["name"] == "Quick" && row(&sheet, "program:vault")["canUse"] == true, "{sheet}");
    sqlx::query("DELETE FROM plugins WHERE key='program:quick'").execute(&world.db).await?;
    let sheet = world.sheet("ada", songs[1]).await?;
    ensure!(row(&sheet, "program:vault")["canUse"] == true, "{sheet}");
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 2);
    world.works().await?;
    for song in &songs { ensure!(world.codec(*song).await?.as_deref() == Some("flac")); }

    // One that isn't here yet plays from nobody, and nothing is to pick until it is.
    let soon: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,source,youtube_video_id) VALUES('Soon','Paper Lanterns','queued','cobalt','video00099') RETURNING id").fetch_one(&world.db).await?;
    let sheet = world.glance("ada", soon).await?;
    ensure!(sheet["saving"] == true && sheet["playing"].is_null() && sheet["versions"] == json!([]) && sheet["askingDone"] == false, "{sheet}");
    ensure!(world.pick("ada", soon, "program:vault").await?.0 == 409 && world.state_of(soon).await?.is_none());
    Ok(())
}

/// While one plugin is still being asked, only songs that the picked one has or is still asked about come in line.
#[tokio::test]
async fn a_slow_plugin_confuses_no_albums_pick() -> Result<()> {
    let Shops { vault, shiny, world, songs, _dir, quick: _quick } = shops(5).await?;
    let some = tunes(&Files::new(&_dir.0).flac, FLAC)[..2].to_vec();
    vault.on_catalog(move |path| told("vault", "Vault", &some, path));
    shiny.before(|_| tokio::time::sleep(Duration::from_secs(5)));
    let id = catalog::album_id("Paper Lanterns", "Late Lines");
    let view = async || -> Result<Value> { Ok(ask(world.port, Some("ada"), "GET", &format!("/api/sources/albums/versions?kind=library&id={id}"), None).await?.1) };
    let begun = std::time::Instant::now();
    until("Vault to answer", Duration::from_secs(4), async || Ok(row(&view().await?, "program:vault")["has"] == 2)).await?;
    // The slow one held nobody up, and a song's own sheet doesn't wait behind the album.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let body = view().await?;
    ensure!(begun.elapsed() < Duration::from_secs(5) && body["askingDone"] == false && row(&body, "program:vault")["has"] == 2, "{body}");
    let use_it = async |source: &str| ask(world.port, Some("ada"), "POST", "/api/sources/albums/versions", Some(json!({"kind": "library", "id": id, "source": source}))).await;
    ensure!(use_it("nonsense").await?.0 == 404 && world.asks().await?.is_empty());
    // Two are to come; one of them plays right now.
    world.listens(&songs[..1]).await?;
    ensure!(use_it("program:vault").await?.1 == json!({"asked": 2, "already": 0, "none": 3}));
    ensure!(world.asks().await?.len() == 2 && sqlx::query_scalar::<_, i32>("SELECT songs FROM better_days").fetch_one(&world.db).await? == 2);
    let body = view().await?;
    let vaults = row(&body, "program:vault");
    ensure!(vaults["getting"] == 1 && vaults["waiting"] == 1 && vaults["note"] == "Takes over as soon as the song stops playing", "{body}");
    // One whose turn came for another plugin just before isn't taken over, and doesn't count for the day.
    sqlx::query("UPDATE better_asks SET state='working' WHERE track_id=$1").bind(songs[1]).execute(&world.db).await?;
    ensure!(better::pick(&world.db, uuid(1), "program:quick", &[songs[1]]).await? == Some(0));
    ensure!(better::pick(&world.db, uuid(1), "program:vault", &[songs[1], songs[2], songs[2]]).await? == Some(1));
    ensure!(sqlx::query_scalar::<_, i32>("SELECT songs FROM better_days").fetch_one(&world.db).await? == 3);
    Ok(())
}

/// The server's own music has no versions, and a member who wants only clean songs never reaches an explicit one.
#[tokio::test]
async fn the_servers_own_music_is_never_replaced() -> Result<()> {
    let Shops { world, songs, _dir, quick: _quick, vault: _vault, shiny: _shiny } = shops(1).await?;
    let own = world.bare_song(1, "flac", 30_000_000, true).await?;
    for who in ["ada", "root"] {
        let sheet = world.glance(who, own).await?;
        ensure!(sheet["own"] == true && sheet["playing"]["name"] == "Your server’s own file" && sheet["playing"]["source"].is_null() && sheet["versions"] == json!([]) && sheet["askingDone"] == true, "{sheet}");
        let (status, body) = world.pick(who, own, "program:vault").await?;
        ensure!(status == 403 && body["error"] == "Mint never replaces your server’s own music.", "{status} {body}");
    }
    sqlx::query("UPDATE tracks SET explicit=true WHERE id=$1").bind(songs[0]).execute(&world.db).await?;
    sqlx::query("UPDATE users SET clean_only=true WHERE id=$1").bind(uuid(1)).execute(&world.db).await?;
    ensure!(world.pick("ada", songs[0], "program:vault").await?.0 == 404);
    ensure!(world.asks().await?.is_empty());
    Ok(())
}

/// A plugin for a whole album, up to a member's daily limit.
#[tokio::test]
async fn a_plugin_is_used_for_a_whole_album_within_the_daily_limit() -> Result<()> {
    let Shops { vault, world, songs, _dir, quick: _quick, shiny: _shiny } = shops(5).await?;
    // Vault has all but the last song, and the first plays from it already.
    let some = tunes(&Files::new(&_dir.0).flac, FLAC)[..4].to_vec();
    vault.on_catalog(move |path| told("vault", "Vault", &some, path));
    ensure!(world.pick("ada", songs[0], "program:vault").await?.0 == 202 && better::one(&world.state).await?);
    let id = catalog::album_id("Paper Lanterns", "Late Lines");
    let view = async |who: &'static str| -> Result<Value> {
        for _ in 0..100 {
            let (status, body) = ask(world.port, Some(who), "GET", &format!("/api/sources/albums/versions?kind=library&id={id}"), None).await?;
            ensure!(status == 200, "{status} {body}");
            if body["askingDone"] == true { return Ok(body); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::bail!("the plugins never answered")
    };
    let body = view("ada").await?;
    println!("album: {body}");
    ensure!(body["songs"] == 5 && *row(&body, "program:vault") == json!({"source": "program:vault", "name": "Vault", "level": "lossless", "has": 4, "of": 5, "best": true, "canUse": true, "plays": 1, "getting": 0, "waiting": 0, "note": null, "distrusted": false}), "{body}");
    ensure!(row(&body, "program:quick")["has"] == 5 && row(&body, "program:quick")["canUse"] == false && row(&body, "program:shiny")["canUse"] == false && row(&body, "program:shiny")["level"] == "unknown", "{body}");
    ensure!(row(&body, "program:quick")["plays"] == 4 && row(&body, "program:shiny")["distrusted"] == true && row(&body, "program:quick")["distrusted"] == false, "{body}");
    ensure!(row(&view("root").await?, "program:quick")["canUse"] == true, "an administrator may go back to the smaller copies");
    let use_it = async |who: &str, source: &str| ask(world.port, Some(who), "POST", "/api/sources/albums/versions", Some(json!({"kind": "library", "id": id, "source": source}))).await;
    // Three songs are one too many for Ada today; nothing is put in line then.
    sqlx::query("UPDATE better_days SET songs=298").execute(&world.db).await?;
    let (status, body) = use_it("ada", "program:vault").await?;
    ensure!(status == 429 && body.to_string().contains("Try again tomorrow"), "{status} {body}");
    ensure!(world.asks().await?.iter().all(|(_, state, ..)| state == "done"));
    sqlx::query("UPDATE better_days SET songs=297").execute(&world.db).await?;
    let (status, body) = use_it("ada", "program:vault").await?;
    ensure!(status == 202 && body == json!({"asked": 3, "already": 1, "none": 1}), "{status} {body}");
    ensure!(use_it("ada", "program:vault").await?.1 == json!({"asked": 0, "already": 4, "none": 1}), "asked already");
    ensure!(row(&view("ada").await?, "program:vault")["getting"] == 3 && row(&view("ada").await?, "program:vault")["canUse"] == false);
    ensure!(use_it("ada", "program:shiny").await?.1 == json!({"asked": 0, "already": 0, "none": 5}));
    // One song more is over the limit too, but administrators have none.
    let (status, _) = world.pick("ada", songs[0], "program:vault").await?;
    ensure!(status == 409, "plays already");
    world.works().await?;
    for song in &songs[..4] { ensure!(world.codec(*song).await?.as_deref() == Some("flac")); }
    ensure!(world.codec(songs[4]).await?.as_deref() == Some("mp3") && world.files_kept()? == 5);
    sqlx::query("INSERT INTO better_days(user_id,day,songs) VALUES($1,current_date,10000)").bind(uuid(2)).execute(&world.db).await?;
    ensure!(world.pick("root", songs[1], "program:quick").await?.0 == 202);
    sqlx::query("UPDATE song_choices SET quality=$2::jsonb WHERE track_id=$1").bind(songs[2]).bind(MP3_128).execute(&world.db).await?;
    let (status, body) = world.pick("ada", songs[2], "program:quick").await?;
    ensure!(status == 429, "{status} {body}");
    for wrong in ["kind=shelf&id=x", "kind=library&id="] {
        ensure!(ask(world.port, Some("ada"), "GET", &format!("/api/sources/albums/versions?{wrong}"), None).await?.0 == 400);
    }
    Ok(())
}

/// An administrator's run of one plugin: members' picks first, stopping, starting again, and everything else of the
/// songs as it was.
#[tokio::test]
async fn an_administrator_uses_a_plugin_for_every_song_it_may_improve() -> Result<()> {
    let Shops { vault, shiny, world, songs, _dir, quick: _quick } = shops(5).await?;
    let mut old = Vec::new();
    for &song in &songs { old.push(world.file(song).await?.2.context("a file")?); }
    // Ada likes one, has another on a playlist, and played a third yesterday.
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2)").bind(uuid(1)).bind(songs[0]).execute(&world.db).await?;
    let playlist: Uuid = sqlx::query_scalar("INSERT INTO playlists(user_id,title,item_count) VALUES($1,'Late',1) RETURNING id").bind(uuid(1)).fetch_one(&world.db).await?;
    sqlx::query("INSERT INTO playlist_tracks(playlist_id,track_id,position) VALUES($1,$2,0)").bind(playlist).bind(songs[1]).execute(&world.db).await?;
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,created_at) VALUES($1,$2,1000,now()-interval '1 day')").bind(uuid(1)).bind(songs[2]).execute(&world.db).await?;
    // The server's own music, and songs from before Mint compared plugins: a small one, and a lossless one.
    let own = world.bare_song(1, "mp3", 2_000_000, true).await?;
    for method in ["GET", "POST", "DELETE"] {
        let body = (method != "GET").then(|| json!({"source": "program:vault"}));
        ensure!(ask(world.port, Some("ada"), method, "/api/admin/sources/versions", body).await?.0 == 403);
    }
    let table = world.table().await?;
    println!("table: {table}");
    ensure!(*row(&table, "program:vault") == json!({"source": "program:vault", "name": "Vault", "level": "lossless", "proven": 212, "better": 5, "estimate": false, "space": row(&table, "program:vault")["space"], "plays": 0, "most": false, "distrusted": false, "best": true, "run": null}), "{table}");
    ensure!(row(&table, "program:vault")["space"].as_i64().is_some_and(|space| space > 0) && row(&table, "program:quick")["space"] == 0 && table["free"].as_u64().is_some_and(|free| free > 0), "{table}");
    let plays = row(&table, "program:quick");
    ensure!(plays["plays"] == 5 && plays["most"] == true && plays["better"] == 0 && plays["best"] == false && plays["level"] == "high", "{table}");
    // Shiny was caught: it counts for what its files were, which is no better.
    ensure!(row(&table, "program:shiny")["better"] == 0 && row(&table, "program:shiny")["level"] != "lossless" && row(&table, "program:shiny")["distrusted"] == true && table["whenAdded"] == "ask", "{table}");
    ensure!(world.run("root", "POST", "program:other").await?.0 == 404 && world.run("root", "POST", "").await?.0 == 400);

    let (status, body) = world.run("root", "POST", "program:vault").await?;
    ensure!(status == 202 && body["queued"] == 5, "{status} {body}");
    let run = &row(&body, "program:vault")["run"];
    ensure!(run["done"] == 0 && run["of"] == 5 && run["paused"].is_null() && run["automatic"] == false && run["startedAt"].is_string(), "{body}");
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 0, "pressing it twice puts nothing in line twice");
    ensure!(world.asks().await?.iter().all(|(track, ..)| *track != own));
    // Meanwhile the monthly look rests, as this does more.
    sqlx::query("UPDATE source_settings SET versions_when_added='auto'").execute(&world.db).await?;
    sqlx::query("UPDATE song_choices SET look_again_at=now()-interval '1 day'").execute(&world.db).await?;
    ensure!(!later::one(&world.state).await?);
    // A member's pick comes before the run: a song that only waits in it can still be picked.
    let sheet = world.sheet("ada", songs[4]).await?;
    ensure!(sheet["pick"].is_null() && row(&sheet, "program:vault")["state"] == "available" && row(&sheet, "program:vault")["canUse"] == true, "{sheet}");
    ensure!(world.pick("ada", songs[4], "program:vault").await?.0 == 202 && better::one(&world.state).await?);
    ensure!(world.codec(songs[4]).await?.as_deref() == Some("flac"), "{:?}", sqlx::query_as::<_, (Uuid, String, Option<String>)>("SELECT track_id,state,why FROM better_asks").fetch_all(&world.db).await?);
    ensure!(row(&world.table().await?, "program:vault")["run"]["of"] == 4);
    ensure!(better::one(&world.state).await? && better::one(&world.state).await?);
    let table = world.table().await?;
    let run = &row(&table, "program:vault")["run"];
    ensure!(run["done"] == 2 && run["of"] == 4 && run["replaced"] == 2 && run["nothing"] == 0 && run["failed"] == 0 && row(&table, "program:vault")["plays"] == 3, "{table}");
    // Every song left plays somewhere.
    let left: Vec<Uuid> = world.asks().await?.into_iter().filter(|(_, state, ..)| state == "waiting").map(|(track, ..)| track).collect();
    world.listens(&left).await?;
    ensure!(row(&world.table().await?, "program:vault")["run"]["paused"] == "listening" && !better::one(&world.state).await?);
    world.silence().await?;

    // Ada picks one more; then the administrator stops. Her pick stays, the run's waiting song doesn't.
    ensure!(left.len() == 2 && world.pick("ada", left[0], "program:vault").await?.0 == 202);
    ensure!(world.run("ada", "DELETE", "program:vault").await?.0 == 403 && world.run("root", "DELETE", "program:quick").await?.1["stopped"] == 0);
    let (status, body) = world.run("root", "DELETE", "program:vault").await?;
    ensure!(status == 200 && body["stopped"] == 1 && row(&body, "program:vault")["run"].is_null() && row(&body, "program:vault")["better"] == 1, "{status} {body}");
    ensure!(world.state_of(left[1]).await?.as_deref() == Some("stopped") && world.state_of(left[0]).await?.as_deref() == Some("waiting"));
    ensure!(world.sheet("ada", left[1]).await?["pick"].is_null(), "members see a stopped one as never asked");
    ensure!(better::one(&world.state).await? && !better::one(&world.state).await?, "nothing else moves after stopping");
    ensure!(world.codec(left[0]).await?.as_deref() == Some("flac") && world.codec(left[1]).await?.as_deref() == Some("mp3"));
    // Starting again takes the stopped one back.
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 1);
    world.works().await?;
    let table = world.table().await?;
    println!("finished: {table}");
    let vaults = row(&table, "program:vault");
    ensure!(vaults["plays"] == 5 && vaults["most"] == true && vaults["better"] == 0 && vaults["best"] == false && vaults["run"].is_null(), "{table}");

    // Every song is now Vault's FLAC, under the same id, and nothing of the old files is left.
    for (n, &song) in songs.iter().enumerate() {
        ensure!(is_flac(&world.plays(song).await?.2) && !Folder::new(&old[n]).exists(), "{n}");
    }
    ensure!(world.files_kept()? == 5 && shiny.count("file") == 0 && vault.count("file") == 5);
    let liked: Uuid = sqlx::query_scalar("SELECT track_id FROM music_likes WHERE user_id=$1").bind(uuid(1)).fetch_one(&world.db).await?;
    let listed: Uuid = sqlx::query_scalar("SELECT track_id FROM playlist_tracks WHERE playlist_id=$1").bind(playlist).fetch_one(&world.db).await?;
    let played: Uuid = sqlx::query_scalar("SELECT track_id FROM music_history WHERE user_id=$1").bind(uuid(1)).fetch_one(&world.db).await?;
    ensure!(liked == songs[0] && listed == songs[1] && played == songs[2]);
    let why = world.why("ada", songs[0]).await?;
    ensure!(why["reason"].as_str().is_some_and(|said| said.starts_with("Used for every song it may improve: Vault had a")) || why["reason"].as_str().is_some_and(|said| said.starts_with("Picked in Versions")), "{why}");
    Ok(())
}

/// Songs from before Mint compared plugins count by their size, and come the worst first.
#[tokio::test]
async fn songs_nobody_looked_at_count_by_their_size() -> Result<()> {
    let Shops { world, songs, _dir, quick: _quick, vault: _vault, shiny: _shiny } = shops(1).await?;
    let (small, fine, lossless) = (world.bare_song(1, "mp3", 1_600_000, false).await?, world.bare_song(2, "opus", 6_000_000, false).await?, world.bare_song(3, "flac", 25_000_000, false).await?);
    let table = world.table().await?;
    ensure!(row(&table, "program:vault")["better"] == 3 && row(&table, "program:vault")["estimate"] == true, "{table}");
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 3);
    let line: Vec<Uuid> = sqlx::query_scalar("SELECT track_id FROM better_asks WHERE state='waiting' ORDER BY server,place,asked_at,track_id").fetch_all(&world.db).await?;
    ensure!(line[0] == small && line.contains(&fine) && line.contains(&songs[0]) && !line.contains(&lossless), "{line:?}");
    Ok(())
}

async fn add_vault(world: &World, dir: &Folder) -> Result<(Arc<std::sync::atomic::AtomicUsize>, tokio::task::JoinHandle<()>)> {
    let fetched = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (port, server) = on_the_web("vault", "Vault", tunes(&Files::new(dir).flac, FLAC), Duration::from_millis(100), fetched.clone()).await?;
    let (status, added) = ask(world.port, Some("root"), "POST", "/api/admin/plugins", Some(json!({"url": format!("http://127.0.0.1:{port}")}))).await?;
    ensure!(status == 200, "{status} {added}");
    Ok((fetched, server))
}

async fn only_quick(songs: usize) -> Result<(World, Vec<Uuid>, Fake, Scratch)> {
    let dir = tempfolder()?;
    let quick = program("quick", "Quick", tunes(&Files::new(&dir.0).mp3_320, MP3_320), None).await;
    let world = world(&[&quick]).await?;
    let mut kept = Vec::new();
    for title in &TITLES[..songs] { kept.push(world.add_song(1, "program:quick", title).await?); }
    // What was there before isn't new.
    ensure!(better::added(&world.state).await?.is_empty());
    Ok((world, kept, quick, dir))
}

/// "Ask me": the administrators are told in Health, and nothing is fetched until one starts it.
#[tokio::test]
async fn a_new_plugins_better_copies_are_told_in_health() -> Result<()> {
    let (world, songs, _quick, dir) = only_quick(2).await?;
    ensure!(world.set(json!({})).await?["whenAdded"] == "ask" && world.set(json!({"whenAdded": "soon"})).await.is_err());
    tokio::spawn(better::run(world.state.clone()));
    let (fetched, _server) = add_vault(&world, &dir.0).await?;
    until("the notice", Duration::from_secs(10), async || Ok(!world.notices().await?.is_empty())).await?;
    let notices = world.notices().await?;
    println!("notice: {}", notices[0]);
    let table = world.table().await?;
    let key = table["rows"].as_array().and_then(|rows| rows.iter().find(|row| row["name"] == "Vault")).and_then(|row| row["source"].as_str()).context("Vault")?.to_owned();
    ensure!(notices.len() == 1 && notices[0]["title"] == "Vault has better copies of 2 songs" && notices[0]["app"] == "sources" && notices[0]["critical"] == false, "{notices:?}");
    ensure!(notices[0]["latest"]["link"] == "/app/manage?tab=sources#versions" && notices[0]["latest"]["source"] == key && notices[0]["latest"]["songs"] == 2, "{notices:?}");
    // It hasn't shown what its files are yet.
    ensure!(row(&table, &key)["better"] == 2 && row(&table, &key)["estimate"] == true && row(&table, &key)["run"].is_null(), "{table}");
    ensure!(world.asks().await?.is_empty() && fetched.load(Ordering::Relaxed) == 0 && better::added(&world.state).await?.is_empty(), "told once");
    // It is no error: not counted as one, and never in the prompt for fixing them, also when it is the one chosen.
    let (_, health) = ask(world.port, Some("root"), "GET", "/api/admin/health", None).await?;
    ensure!(health["totals"]["open"] == 0 && health["days"].as_array().is_some_and(|days| days.iter().all(|day| day["errors"] == 0)), "{health}");
    for chosen in [json!([]), json!([notices[0]["id"]])] {
        let (status, body) = ask(world.port, Some("root"), "POST", "/api/admin/health/prompt", Some(json!({"ids": chosen, "short": true}))).await?;
        ensure!(status == 200 && body["issues"] == 0, "{status} {body}");
    }
    // Starting its run settles the notice.
    ensure!(world.run("root", "POST", &key).await?.1["queued"] == 2 && world.notices().await?.is_empty());
    until("the first song", Duration::from_secs(20), async || Ok(world.codec(songs[0]).await?.as_deref() == Some("flac") || world.codec(songs[1]).await?.as_deref() == Some("flac"))).await?;
    Ok(())
}

/// A notice goes when it isn't true any more, and one that couldn't be written comes the next time.
#[tokio::test]
async fn a_notice_is_never_lost_and_goes_with_its_plugin() -> Result<()> {
    let (world, songs, _quick, dir) = only_quick(2).await?;
    let (_fetched, _server) = add_vault(&world, &dir.0).await?;
    sqlx::query("ALTER TABLE telemetry_issue_days RENAME TO away").execute(&world.db).await?;
    ensure!(better::added(&world.state).await.is_err());
    sqlx::query("ALTER TABLE away RENAME TO telemetry_issue_days").execute(&world.db).await?;
    let told = better::added(&world.state).await?;
    ensure!(told.len() == 1 && told[0].1 == 2 && world.notices().await?.len() == 1, "{told:?}");
    let key = told[0].0.clone();
    // One of the songs gets better another way.
    sqlx::query("UPDATE song_choices SET quality=$2::jsonb WHERE track_id=$1").bind(songs[0]).bind(FLAC).execute(&world.db).await?;
    ensure!(better::added(&world.state).await?.is_empty());
    let notices = world.notices().await?;
    ensure!(notices.len() == 1 && notices[0]["title"] == "Vault has better copies of 1 song" && notices[0]["latest"]["songs"] == 1 && notices[0]["events"] == 1, "{notices:?}");
    sqlx::query("UPDATE plugins SET enabled=false WHERE key=$1").bind(&key).execute(&world.db).await?;
    better::added(&world.state).await?;
    ensure!(world.notices().await?.is_empty());
    Ok(())
}

/// "Use them by itself": the run starts when the plugin is added, and a song that plays waits.
#[tokio::test]
async fn a_new_plugins_better_copies_are_used_by_itself() -> Result<()> {
    let (world, songs, _quick, dir) = only_quick(2).await?;
    ensure!(world.set(json!({"whenAdded": "auto"})).await?["whenAdded"] == "auto");
    world.listens(&songs[1..]).await?;
    sqlx::query("UPDATE connected_devices SET heard_at=now()+interval '1 hour'").execute(&world.db).await?;
    tokio::spawn(better::run(world.state.clone()));
    let (fetched, _server) = add_vault(&world, &dir.0).await?;
    until("the run to start", Duration::from_secs(10), async || Ok(world.asks().await?.len() == 2)).await?;
    until("the first song", Duration::from_secs(30), async || Ok(world.state_of(songs[0]).await?.as_deref() == Some("done"))).await?;
    ensure!(world.state_of(songs[1]).await?.as_deref() == Some("waiting") && world.codec(songs[1]).await?.as_deref() == Some("mp3") && world.notices().await?.is_empty());
    let table = world.table().await?;
    let run = table["rows"].as_array().and_then(|rows| rows.iter().find(|row| row["name"] == "Vault")).map(|row| &row["run"]).context("Vault")?;
    ensure!(run["automatic"] == true && run["done"] == 1 && run["of"] == 2 && run["paused"] == "listening", "{table}");
    // Afterwards it comes too.
    world.silence().await?;
    until("the song that played", Duration::from_secs(60), async || Ok(world.state_of(songs[1]).await?.as_deref() == Some("done"))).await?;
    ensure!(world.codec(songs[1]).await?.as_deref() == Some("flac") && world.files_kept()? == 2 && fetched.load(Ordering::Relaxed) == 2);
    Ok(())
}

/// "Never" and "Ask me": a new plugin changes nothing, and no song that nobody picked is replaced.
#[tokio::test]
async fn a_new_plugin_starts_nothing_when_switched_off() -> Result<()> {
    let (world, songs, _quick, dir) = only_quick(2).await?;
    ensure!(world.set(json!({"whenAdded": "never"})).await?["whenAdded"] == "never");
    let (fetched, _server) = add_vault(&world, &dir.0).await?;
    ensure!(better::added(&world.state).await?.is_empty() && world.asks().await?.is_empty() && world.notices().await?.is_empty());
    // Nor is it new any more once Mint asks again.
    world.set(json!({"whenAdded": "ask"})).await?;
    ensure!(better::added(&world.state).await?.is_empty() && world.notices().await?.is_empty() && fetched.load(Ordering::Relaxed) == 0);
    ensure!(!later::one(&world.state).await?);
    sqlx::query("UPDATE song_choices SET look_again_at=now()-interval '1 minute' WHERE track_id=$1").bind(songs[0]).execute(&world.db).await?;
    ensure!(!later::one(&world.state).await? && world.codec(songs[0]).await?.as_deref() == Some("mp3"));
    world.set(json!({"whenAdded": "auto"})).await?;
    ensure!(later::one(&world.state).await?);
    ensure!(world.codec(songs[0]).await?.as_deref() == Some("flac") && world.codec(songs[1]).await?.as_deref() == Some("mp3"));
    Ok(())
}

/// The server keeps MP3s at most, so no FLAC comes, whatever the plugins have.
#[tokio::test]
async fn the_servers_highest_quality_caps_every_version() -> Result<()> {
    let Shops { vault, world, songs, _dir, quick: _quick, shiny: _shiny } = shops(2).await?;
    world.set(json!({"highest": "compressed"})).await?;
    ensure!(row(&world.table().await?, "program:vault")["better"] == 0);
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 0);
    let sheet = world.sheet("root", songs[0]).await?;
    let vaults = row(&sheet, "program:vault");
    ensure!(vaults["canUse"] == false && vaults["note"] == "Above this server’s highest quality." && world.pick("root", songs[0], "program:vault").await?.0 == 403, "{sheet}");
    // With the limit at CD quality, Vault's FLAC comes.
    world.set(json!({"highest": "cd"})).await?;
    ensure!(row(&world.sheet("ada", songs[0]).await?, "program:vault")["best"] == true);
    ensure!(world.run("root", "POST", "program:vault").await?.1["queued"] == 2);
    // The limit drops again before they came.
    world.set(json!({"highest": "compressed"})).await?;
    ensure!(better::one(&world.state).await? && vault.count("file") == 0);
    world.set(json!({"highest": "cd"})).await?;
    world.works().await?;
    ensure!(vault.count("file") == 1 && world.files_kept()? == 2);
    Ok(())
}

#[test]
fn only_a_new_or_better_plugin_counts_as_added() {
    let prints = |all: &[&str]| all.iter().map(|print| (*print).to_owned()).collect::<Vec<_>>();
    let before = prints(&["program:a=4", "program:b=2"]);
    assert!(better::risen(&before, &before).is_empty());
    assert!(better::risen(&before, &prints(&["program:a=4", "program:b=1"])).is_empty() && better::risen(&before, &prints(&["program:a=4"])).is_empty());
    assert_eq!(better::risen(&before, &prints(&["program:a=4", "program:b=3", "program:c=1"])), ["program:b", "program:c"]);
    // One that lost its standing, such as when it sent fakes, and got it back isn't new: the most each ever counted
    // for is remembered.
    let caught = better::remembered(&before, &prints(&["program:a=2", "program:b=2"]));
    assert_eq!(caught, before);
    assert!(better::risen(&caught, &before).is_empty());
    assert_eq!(better::remembered(&before, &prints(&["program:c=1"])), prints(&["program:a=4", "program:b=2", "program:c=1"]));
}

/// Mint can't tell from the figures what a plugin said of each song, so one file that was worse doesn't mark it.
#[test]
fn one_overstated_file_of_many_doesnt_mark_a_plugin() {
    let plugin = |saved, overstated, lossless| {
        let sums = Sums { tried: saved, saved, overstated, lossless, start_ms: 200 * saved, fetch_ms: 500 * saved, bytes: 6_400_000 * saved, seconds: 200 * saved };
        better::Plugin { key: "program:a".into(), name: "A".into(), here: true, sums, ceiling: choose::Level::Lossless }
    };
    assert!(!plugin(501, 1, 0).distrusted() && plugin(501, 1, 0).reach() == choose::Level::VeryGood);
    assert!(plugin(10, 6, 0).distrusted() && !plugin(10, 4, 9).distrusted());
}
