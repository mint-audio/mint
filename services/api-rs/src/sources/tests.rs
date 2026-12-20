//! Stand-in sources with music made on the spot: what Mint takes, replaces, writes down and shows.
use super::*;
use crate::{analysis_read::tests::{isolated_database, serve, state as fresh, uuid, Postgres, Scratch, Server}, plugins::{songs, tests::{greeted, members, raw_status}}, themes::tests::ask};
use anyhow::{ensure, Context, Result};
use mint_plugin::fake::{Fake, Told};
use std::{path::PathBuf, sync::atomic::{AtomicBool, Ordering}};

const SECONDS: i32 = 6;

/// Six seconds of noise, encoded by ffmpeg with these arguments.
fn noise(scratch: &Folder, name: &str, args: &[&str]) -> Vec<u8> {
    let path = scratch.join(name);
    let done = std::process::Command::new(std::env::var("FFMPEG_PATH").unwrap_or("/usr/bin/ffmpeg".into()))
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "anoisesrc=d=6:r=44100:a=0.4:c=pink"]).args(args).arg(&path).status().unwrap();
    assert!(done.success(), "{name}");
    std::fs::read(path).unwrap()
}

struct Sounds { flac: Vec<u8>, mp3: Vec<u8>, /** Lossless by name only. */ upscaled: Vec<u8> }

impl Sounds {
    fn new(scratch: &Folder) -> Self {
        Self { flac: noise(scratch, "a.flac", &["-sample_fmt", "s16"]), mp3: noise(scratch, "a.mp3", &["-b:a", "128k"]), upscaled: noise(scratch, "b.flac", &["-af", "firequalizer=gain='if(lt(f,15500),0,-INF)'", "-sample_fmt", "s16"]) }
    }
}

const FLAC: &str = r#"{"codec":"flac","lossless":true,"sampleRate":44100,"bitDepth":16,"bitrate":900}"#;
const MP3: &str = r#"{"codec":"mp3","lossless":false,"bitrate":128}"#;

/// A source with one song, which it finds for any words.
async fn shop(id: &'static str, name: &'static str, title: &'static str, quality: &'static str, audio: &[u8]) -> Fake {
    let fake = Fake::catalog(id, name).await;
    sell(&fake, id, name, title, quality, audio);
    fake
}

fn sell(fake: &Fake, id: &'static str, name: &'static str, title: &'static str, quality: &'static str, audio: &[u8]) {
    let audio = audio.to_vec();
    fake.on_catalog(move |path| {
        let quality = serde_json::from_str::<Value>(quality).unwrap_or_default();
        let song = json!({"id": "s1", "type": "song", "name": title, "artist": "Paper Lanterns", "album": "Small Hours", "duration": SECONDS, "poster": "cover.png", "quality": quality});
        Told::Json(match path {
            "manifest.json" => json!({"id": id, "name": name, "version": "1", "resources": ["catalog", "stream"], "catalogs": [{"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]}),
            "stream/song/s1.json" => json!({"streams": [{"url": "audio/1", "quality": quality}]}),
            "audio/1" if audio.is_empty() => return Told::Missing,
            "audio/1" => return Told::File("audio/flac", audio.clone()),
            path if path.starts_with("catalog/song/find/") => json!({"metas": [song]}),
            _ => return Told::Missing,
        })
    });
}

struct World { state: State, port: u16, db: PgPool, folder: PathBuf, _server: Server, _postgres: Postgres, _scratch: Scratch }

async fn world(fakes: &[&Fake]) -> Result<World> {
    let (scratch, postgres, db) = isolated_database().await?;
    members(&db).await?;
    let folder = scratch.0.join("songs");
    std::fs::create_dir_all(&folder)?;
    let mut state = fresh(db.clone(), &scratch.0);
    state.acquired_dir = Some(folder.clone());
    state.programs = Arc::new(fakes.iter().map(|fake| fake.plugin()).collect::<Vec<_>>().into());
    let (server, port) = serve(state.clone()).await?;
    greeted(&db, fakes.len() as i64).await?;
    Ok(World { state, port, db, folder, _server: server, _postgres: postgres, _scratch: scratch })
}

impl World {
    /// Somebody asks for the song of one source.
    async fn request(&self, user: u128, source: &str) -> Result<Uuid> {
        let plugin = plugins::supply::all(&self.state).await.into_iter().find(|plugin| plugin.key() == source).context("the source")?;
        let (_, found) = ask(self.port, Some("ada"), "GET", "/api/plugins/search?q=night%20bus&kind=song", None).await?;
        let row = found["results"].as_array().context("results")?.iter().find(|row| row["origin"]["from"] == plugin.name()).context("its song")?;
        let picked = songs::find(&self.state, row["provider_id"].as_str().unwrap_or_default()).await?.context("the song")?;
        let mut tx = self.db.begin().await?;
        let accepted = songs::admit(&mut tx, uuid(user), &picked).await.map_err(|_| anyhow::anyhow!("refused"))?;
        tx.commit().await?;
        Ok(accepted.track_id)
    }

    async fn fetch(&self, source: &str) -> Result<Uuid> {
        let track = self.request(1, source).await?;
        songs::run_now(&self.state, track).await;
        Ok(track)
    }

    async fn file(&self, track: Uuid) -> Result<(String, Option<String>, Option<String>)> {
        Ok(sqlx::query_as("SELECT stage::text,codec,file_path FROM tracks WHERE id=$1").bind(track).fetch_one(&self.db).await?)
    }

    async fn why(&self, who: &str, track: Uuid) -> Result<Value> {
        let (status, why) = ask(self.port, Some(who), "GET", &format!("/api/sources/songs/{track}"), None).await?;
        ensure!(status == 200, "{status} {why}");
        Ok(why)
    }

    async fn day(&self, source: &str) -> Result<(i64, i64, i64, i64, i64)> {
        // The figures are written behind everybody's back.
        tokio::time::sleep(Duration::from_millis(150)).await;
        Ok(sqlx::query_as("SELECT coalesce(sum(asked),0),coalesce(sum(had),0),coalesce(sum(tried),0),coalesce(sum(saved),0),coalesce(sum(overstated),0) FROM source_days WHERE source=$1").bind(source).fetch_one(&self.db).await?)
    }

    async fn set(&self, change: Value) -> Result<Value> {
        let (status, body) = ask(self.port, Some("root"), "PUT", "/api/admin/sources", Some(change)).await?;
        ensure!(status == 200, "{status} {body}");
        Ok(body)
    }

    /// As if the sources had sent a few songs before.
    async fn history(&self, source: &str, start_ms: i64, saved: i32, overstated: i32) -> Result<()> {
        sqlx::query("INSERT INTO source_days(day,source,asked,had,tried,saved,start_ms,fetch_ms,bytes,seconds,overstated) VALUES(current_date-1,$1,$2,$2,$2,$2,$3*$2,1000*$2,20000000*$2,200*$2,$4)")
            .bind(source).bind(saved).bind(start_ms).bind(overstated).execute(&self.db).await?;
        Ok(())
    }
}

#[tokio::test]
async fn the_better_source_supplies_the_song_and_says_why() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let (plain, fine) = (shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await, shop("fine", "Fine", "Night Bus", FLAC, &sounds.flac).await);
    let world = world(&[&plain, &fine]).await?;
    let track = world.fetch("program:plain").await?;
    let (stage, codec, path) = world.file(track).await?;
    ensure!(stage == "ready" && codec.as_deref() == Some("flac") && path.is_some_and(|path| Folder::new(&path).starts_with(&world.folder)));
    ensure!(plain.count("audio/1") == 0, "only one source is asked for the file");
    let why = world.why("ada", track).await?;
    ensure!(why["mode"] == "balanced" && why["reason"] == "Fine had the best quality (lossless) of those that start quickly." && why["quality"]["lossless"] == true && why["quality"]["sampleRate"] == 44100 && why["quality"]["bitDepth"] == 16, "{why}");
    ensure!(why["offers"][0]["source"] == "program:plain" && why["offers"][0]["taken"] == false && why["offers"][1]["taken"] == true && why["offers"][1]["answer"] == "yes", "{why}");
    ensure!(world.day("program:fine").await? == (1, 1, 1, 1, 0) && world.day("program:plain").await? == (0, 0, 0, 0, 0));
    ensure!(std::fs::read_dir(&world.folder)?.count() == 1, "nothing is left behind");
    // The song says where its file came from, and what may be sold goes by that.
    let origin: Value = sqlx::query_scalar("SELECT origin FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(origin["from"] == "Fine" && origin["source"] == "program:fine" && origin["license"].is_null(), "{origin}");
    ensure!(world.request(2, "program:plain").await? == track);
    let again: Value = sqlx::query_scalar("SELECT origin FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(again == origin, "asking for the song again doesn't change where its file came from: {again}");
    ensure!(ask(world.port, Some("ada"), "GET", &format!("/api/sources/songs/{}", uuid(99)), None).await?.0 == 404);
    Ok(())
}

#[tokio::test]
async fn a_single_source_takes_no_time_and_is_never_asked_twice() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let world = world(&[&plain]).await?;
    let track = world.request(1, "program:plain").await?;
    let (.., wanted) = plugins::supply::wanted(&world.state, track).await.context("the song")?;
    let (before, begun) = (plain.calls().len(), std::time::Instant::now());
    ensure!(plan(&world.state, &wanted).await.is_none());
    let took = begun.elapsed();
    println!("choosing with one source: {took:?}");
    ensure!(took < Duration::from_millis(250) && plain.calls().len() == before, "{took:?}");
    songs::run_now(&world.state, track).await;
    let why = world.why("ada", track).await?;
    ensure!(why["reason"] == "Plain was the only source for this song." && why["quality"]["codec"] == "mp3", "{why}");
    // Its own file: the song says where it is from as before, and it is marked as another source's for nobody.
    let origin: Value = sqlx::query_scalar("SELECT origin FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(origin["from"] == "Plain" && origin.get("source").is_none(), "{origin}");
    // Switched off, it supplies nothing any more.
    let body = world.set(json!({"on": {"program:plain": false}})).await?;
    ensure!(body["sources"][0]["on"] == false && body["sources"][0]["managed"] == "launcher", "{body}");
    ensure!(plan(&world.state, &wanted).await.is_some_and(|plan| plan.order.is_empty()));
    Ok(())
}

#[tokio::test]
async fn another_version_never_stands_in() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let fine = shop("fine", "Fine", "Night Bus (Live)", FLAC, &sounds.flac).await;
    let same = shop("same", "Same", "Something Else", FLAC, &sounds.flac).await;
    let world = world(&[&plain, &fine, &same]).await?;
    let track = world.fetch("program:plain").await?;
    ensure!(world.file(track).await?.1.as_deref() == Some("mp3"));
    let why = world.why("ada", track).await?;
    ensure!(why["offers"][1]["answer"] == "no" && why["offers"][2]["answer"] == "no" && why["reason"] == "Only Plain had it.", "{why}");
    for (own, other) in [("Night Bus (Live)", "Night Bus"), ("Night Bus (Remix)", "Night Bus (Live)"), ("Night Bus (2011 Remaster)", "Night Bus"), ("Night Train", "Night Train (Remix)")] {
        sell(&fine, "fine", "Fine", other, FLAC, &sounds.flac);
        sell(&same, "same", "Same", own, FLAC, &sounds.flac);
        let wanted = wanted(own, SECONDS);
        for plugin in plugins::supply::all(&world.state).await {
            let heard = plugin.offer(&world.db, &wanted, None, Highest::Any).await;
            match plugin.key() {
                "program:fine" => ensure!(heard == Heard::No, "{own} is not {other}"),
                "program:same" => ensure!(matches!(heard, Heard::Yes(_)), "{own}: {heard:?}"),
                _ => {}
            }
        }
    }
    Ok(())
}

/// Night Bus, or another title, of one source.
fn wanted(title: &str, seconds: i32) -> Wanted {
    Wanted { track: Uuid::new_v4().to_string(), source: "program:plain".into(), item: "s1".into(), quality: Quality::default(), explicit: None,
        song: acquisition::import_resolution::ImportMetadata { title: title.into(), artists: vec!["Paper Lanterns".into()], album: None, duration_ms: Some(seconds * 1000), isrc: None } }
}

#[tokio::test]
async fn a_liar_is_found_out_and_loses_its_advantage() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let (plain, liar) = (shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await, shop("liar", "Liar", "Night Bus", FLAC, &sounds.upscaled).await);
    let world = world(&[&plain, &liar]).await?;
    let track = world.fetch("program:plain").await?;
    let why = world.why("ada", track).await?;
    ensure!(why["quality"]["codec"] == "flac" && why["quality"]["lossless"] == false, "an upscaled file isn't lossless: {why}");
    ensure!(world.day("program:liar").await?.4 == 1);
    // Real lossless music isn't taken for that.
    let real = acquisition::inspect(std::fs::File::open(dir.0.join("a.flac"))?).await.context("a file")?;
    ensure!(real.lossless == Some(true) && real.bit_depth == Some(16) && real.sample_rate == Some(44_100), "{real:?}");
    // After doing it again and again its word counts no more than that of others.
    world.history("program:liar", 300, 4, 4).await?;
    world.history("program:plain", 200, 4, 0).await?;
    let (.., wanted) = plugins::supply::wanted(&world.state, track).await.context("the song")?;
    let mut again = wanted.clone();
    again.track = Uuid::new_v4().to_string();
    let plan = plan(&world.state, &again).await.context("a plan")?;
    let known = plan.offers.iter().find(|offer| offer.source == "program:liar").context("the liar")?;
    ensure!(!known.past.honest() && !plan.later, "{plan:?}");
    Ok(())
}

#[tokio::test]
async fn a_slow_source_holds_nothing_up_and_its_better_copy_comes_later_once() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let (plain, slow) = (shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await, shop("slow", "Slow", "Night Bus", FLAC, &sounds.flac).await);
    let world = world(&[&plain, &slow]).await?;
    world.set(json!({"lookMs": 500})).await?;
    let track = world.request(1, "program:plain").await?;
    let waits = Arc::new(AtomicBool::new(true));
    let held = waits.clone();
    slow.before(move |_| { let held = held.clone(); async move { if held.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(1200)).await; } } });
    let begun = std::time::Instant::now();
    songs::run_now(&world.state, track).await;
    println!("a song with a source that is late: {:?}", begun.elapsed());
    let (_, codec, old) = world.file(track).await?;
    ensure!(codec.as_deref() == Some("mp3"));
    ensure!(world.why("ada", track).await?["offers"][1]["answer"] == "silent");
    tokio::time::sleep(Duration::from_millis(1800)).await;
    waits.store(false, Ordering::Relaxed);
    let due: bool = sqlx::query_scalar("SELECT look_again_at<=now() FROM song_choices WHERE track_id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(due, "the late answer counts after all");
    // Not while somebody listens to it.
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms) VALUES($1,$2,1000)").bind(uuid(1)).bind(track).execute(&world.db).await?;
    ensure!(!later::one(&world.state).await?);
    sqlx::query("UPDATE music_history SET created_at=now()-interval '3 hours'").execute(&world.db).await?;
    ensure!(!later::one(&world.state).await?, "only the songs that somebody picks, unless the server uses better copies by itself");
    world.set(json!({"whenAdded": "auto"})).await?;
    ensure!(later::one(&world.state).await?);
    let (stage, codec, new) = world.file(track).await?;
    ensure!(stage == "ready" && codec.as_deref() == Some("flac") && new != old && !Folder::new(&old.unwrap()).exists() && Folder::new(&new.unwrap()).exists());
    let why = world.why("ada", track).await?;
    ensure!(why["reason"] == "Slow had a better copy than the first one, so it took its place." && why["offers"].as_array().is_some_and(|offers| offers.iter().any(|offer| offer["taken"] == true && offer["source"] == "program:slow")), "{why}");
    // And not again and again.
    ensure!(!later::one(&world.state).await?);
    sqlx::query("UPDATE song_choices SET look_again_at=now()").execute(&world.db).await?;
    ensure!(!later::one(&world.state).await?);
    sqlx::query("UPDATE song_choices SET look_again_at=now(),replaced=3").execute(&world.db).await?;
    ensure!(!later::one(&world.state).await?);
    ensure!(std::fs::read_dir(&world.folder)?.count() == 1);
    Ok(())
}

#[tokio::test]
async fn a_dead_source_and_a_broken_download_lead_to_the_next_one() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let broken = shop("broken", "Broken", "Night Bus", FLAC, &[]).await;
    let noise = shop("noise", "Noise", "Night Bus", FLAC, b"this is no music at all").await;
    let mut dead = shop("dead", "Dead", "Night Bus", FLAC, &sounds.flac).await;
    let world = world(&[&plain, &broken, &noise, &dead]).await?;
    let track = world.request(1, "program:plain").await?;
    dead.stop().await;
    songs::run_now(&world.state, track).await;
    ensure!(world.file(track).await?.1.as_deref() == Some("mp3"), "{:?}", world.file(track).await?);
    let why = world.why("ada", track).await?;
    let said = |name: &str| why["offers"].as_array().unwrap().iter().find(|offer| offer["name"] == name).map(|offer| offer["answer"].clone()).unwrap_or_default();
    ensure!(said("Broken") == "failed" && said("Noise") == "failed" && said("Dead") == "silent" && said("Plain") == "yes", "{why}");
    ensure!(why["reason"].as_str().is_some_and(|reason| reason.ends_with("was the first choice, but its download failed. Plain was next.")), "{why}");
    ensure!(world.day("program:broken").await?.2 == 1 && world.day("program:broken").await?.3 == 0);
    ensure!(std::fs::read_dir(&world.folder)?.count() == 1);
    Ok(())
}

#[tokio::test]
async fn members_have_wishes_within_the_servers_limits() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let (plain, fine) = (shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await, shop("fine", "Fine", "Night Bus", FLAC, &sounds.flac).await);
    let world = world(&[&plain, &fine]).await?;
    world.history("program:plain", 200, 10, 0).await?;
    world.history("program:fine", 9000, 10, 0).await?;
    let me = |body: Value| ask(world.port, Some("ada"), "PUT", "/api/sources", Some(body));
    let (status, mine) = ask(world.port, Some("ada"), "GET", "/api/sources", None).await?;
    ensure!(status == 200 && mine["mode"].is_null() && mine["order"].is_null() && mine["mayChoose"] == true && mine["server"] == json!({"mode": "balanced", "highest": "cd"}) && mine["sources"].as_array().is_some_and(|all| all.len() == 2), "{mine}");
    ensure!(mine["sources"][0]["stats"]["startMs"].is_number() && mine["sources"][0]["here"] == true && mine["sources"][0]["volunteers"] == 0, "{mine}");
    ensure!(me(json!({"mode": "loudest"})).await?.0 == 400 && me(json!({"order": "x"})).await?.0 == 400);

    let track = world.request(1, "program:plain").await?;
    let (.., wanted) = plugins::supply::wanted(&world.state, track).await.context("the song")?;
    let first = || async { let plan = plan(&world.state, &wanted).await.context("a plan")?; anyhow::Ok((plan.offers[plan.order[0]].name.clone(), plan.mode.name(), plan.later)) };
    ensure!(first().await? == ("Plain".into(), "balanced", true), "quick now and better later");
    ensure!(me(json!({"mode": "fastest"})).await?.1["mode"] == "fastest");
    ensure!(first().await? == ("Plain".into(), "fastest", false));
    ensure!(me(json!({"mode": "best"})).await?.0 == 200);
    ensure!(first().await? == ("Fine".into(), "best", false));
    // Two members differ: the better copy is for both.
    me(json!({"mode": "fastest"})).await?;
    ensure!(world.request(2, "program:plain").await? == track);
    ask(world.port, Some("root"), "PUT", "/api/sources", Some(json!({"mode": "best"}))).await?;
    ensure!(first().await? == ("Fine".into(), "best", false));
    // But only within the limit of the server.
    world.set(json!({"highest": "compressed"})).await?;
    ensure!(first().await?.0 == "Plain");
    world.set(json!({"highest": "cd"})).await?;
    ask(world.port, Some("root"), "PUT", "/api/sources", Some(json!({"mode": null}))).await?;
    sqlx::query("DELETE FROM user_tracks WHERE user_id=$1").bind(uuid(2)).execute(&world.db).await?;
    let (_, ordered) = me(json!({"mode": "order", "order": ["program:fine", "program:gone", "program:fine"]})).await?;
    ensure!(ordered["order"] == json!(["program:fine", "program:gone"]) && ordered["sources"][0]["id"] == "program:fine", "{ordered}");
    ensure!(first().await? == ("Fine".into(), "order", false));
    // Who may not choose gets what the server has.
    world.set(json!({"membersChoose": false, "mode": "fastest"})).await?;
    ensure!(me(json!({"mode": "best"})).await?.0 == 403 && first().await? == ("Plain".into(), "fastest", false));
    let body = world.set(json!({"order": ["program:fine", "program:plain"], "on": {"program:fine": false}, "lookMs": 1000})).await?;
    ensure!(body["lookMs"] == 1000 && body["sources"][0]["id"] == "program:fine" && body["sources"][0]["on"] == false && body["mode"] == "fastest", "{body}");
    ensure!(plan(&world.state, &wanted).await.is_none(), "one is left");
    ensure!(ask(world.port, Some("ada"), "GET", "/api/sources", None).await?.1["sources"].as_array().is_some_and(|all| all.len() == 1));
    for wrong in [json!({"lookMs": 5}), json!({"mode": "x"}), json!({"order": [1]}), json!({"on": {"program:fine": "yes"}})] {
        ensure!(ask(world.port, Some("root"), "PUT", "/api/admin/sources", Some(wrong.clone())).await?.0 == 400, "{wrong}");
    }
    ensure!(ask(world.port, Some("ada"), "GET", "/api/admin/sources", None).await?.0 == 403);
    Ok(())
}

#[tokio::test]
async fn somebody_who_wants_the_best_has_a_kept_song_looked_at_again() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let world = world(&[&plain]).await?;
    let track = world.fetch("program:plain").await?;
    let due = || async { anyhow::Ok(sqlx::query_scalar::<_, bool>("SELECT look_again_at<=now() FROM song_choices WHERE track_id=$1").bind(track).fetch_one(&world.db).await?) };
    world.request(2, "program:plain").await?;
    ensure!(!due().await?, "nobody wants more");
    ask(world.port, Some("root"), "PUT", "/api/sources", Some(json!({"mode": "best"}))).await?;
    world.request(2, "program:plain").await?;
    ensure!(due().await?);
    world.set(json!({"whenAdded": "auto"})).await?;
    ensure!(!later::one(&world.state).await?, "no other source has it");
    // Having looked in vain, Mint doesn't at once again.
    sqlx::query("UPDATE song_choices SET chosen_at=chosen_at-interval '1 day'").execute(&world.db).await?;
    world.request(2, "program:plain").await?;
    ensure!(!due().await?);
    Ok(())
}

impl World {
    /// As if a source had sent songs before: how many, how many of them were lossless and how many worse than it said.
    async fn proof(&self, source: &str, start_ms: i64, saved: i32, lossless: i32, overstated: i32) -> Result<()> {
        sqlx::query("INSERT INTO source_days(day,source,asked,had,tried,saved,start_ms,fetch_ms,bytes,seconds,lossless,overstated) VALUES(current_date-1,$1,$2,$2,$2,$2,$3*$2,1000*$2,20000000::bigint*$2,200*$2,$4,$5)")
            .bind(source).bind(saved).bind(start_ms).bind(lossless).bind(overstated).execute(&self.db).await?;
        Ok(())
    }
}

#[tokio::test]
async fn figures_and_the_comparison_are_for_administrators() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let (plain, fine) = (shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await, shop("fine", "Fine", "Night Bus", FLAC, &sounds.flac).await);
    let world = world(&[&plain, &fine]).await?;
    let track = world.fetch("program:plain").await?;
    world.history("program:gone", 100, 2, 1).await?;
    world.day("program:fine").await?;
    sqlx::query("INSERT INTO source_days(day,source,tried) VALUES(current_date-40,'program:fine',7)").execute(&world.db).await?;
    let (status, page) = ask(world.port, Some("root"), "GET", "/api/admin/sources/stats?days=7", None).await?;
    let of = |page: &Value, id: &str| page["sources"].as_array().unwrap().iter().find(|source| source["id"] == id).cloned().unwrap_or_default();
    let found = of(&page, "program:fine");
    ensure!(status == 200 && page["days"] == 7 && found["total"]["songs"] == 1 && found["total"]["tried"] == 1 && found["total"]["lossless"] == 1.0 && found["computers"][0]["worker"].is_null() && found["daily"][0]["saved"] == 1, "{page}");
    ensure!(of(&page, "program:gone")["name"] == "gone" && of(&page, "program:gone")["total"]["overstated"] == 0.5, "{page}");
    ensure!(of(&ask(world.port, Some("root"), "GET", "/api/admin/sources/stats?days=90", None).await?.1, "program:fine")["total"]["tried"] == 8);

    let compare = "/api/admin/sources/compare";
    compare::forget();
    ensure!(ask(world.port, Some("ada"), "POST", compare, Some(json!({}))).await?.0 == 403);
    ensure!(ask(world.port, Some("root"), "GET", compare, None).await?.1["state"] == "none");
    ensure!(ask(world.port, Some("root"), "POST", compare, Some(json!({"trackIds": ["x"]}))).await?.0 == 400);
    let (status, begun) = ask(world.port, Some("root"), "POST", compare, Some(json!({"trackIds": [track]}))).await?;
    ensure!(status == 200 && begun["total"] == 1, "{begun}");
    let mut done = Value::Null;
    for _ in 0..100 {
        done = ask(world.port, Some("root"), "GET", compare, None).await?.1;
        if done["state"] == "done" { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let offers = done["songs"][0]["offers"].as_array().context("offers")?;
    ensure!(done["state"] == "done" && offers.len() == 2 && offers.iter().all(|offer| offer["speed"].as_f64().is_some_and(|speed| speed > 0.0)) && done["songs"][0]["reason"].is_string(), "{done}");
    ensure!(ask(world.port, Some("root"), "POST", compare, Some(json!({}))).await?.0 == 409, "not all the time");
    ensure!(std::fs::read_dir(&world.folder)?.count() == 1, "nothing of it is kept");
    compare::forget();
    Ok(())
}

/// A folder for made-up music, gone with the test.
fn tempfolder() -> Result<Scratch> {
    let root = std::env::var_os("MINT_TEST_SCRATCH_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = root.join(format!(".sounds-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&path)?;
    Ok(Scratch(path))
}

// ---- Volunteers ------------------------------------------------------------------------------------------------

/// A volunteer's program, as far as the server sees it.
struct Helper { at: String, token: &'static str, web: reqwest::Client }

impl Helper {
    async fn new(world: &World, n: u128, token: &'static str, protocol: i64) -> Result<Self> {
        sqlx::query("INSERT INTO workers(id,user_id,name,token_hash,token_hint,status,kinds,approved_at) VALUES($1,$2,$3,$4,'hint','active','{\"acquisition\":true,\"analysis\":false}',now())")
            .bind(uuid(n)).bind(uuid(2)).bind(format!("Computer {n}")).bind(hex::encode(Sha256::digest(token))).execute(&world.db).await?;
        let helper = Self { at: format!("http://127.0.0.1:{}/api/agent/v1", world.port), token, web: reqwest::Client::builder().no_proxy().build()? };
        let mut beat = json!({"version": "1", "protocol": protocol, "capabilities": {"acquisition": true}, "tools": {}});
        if protocol < 3 { beat["tools"]["ytdlp"] = json!("2026.1.1") } else {
            beat["plugins"] = json!([{"id": "rare", "name": "Rare", "version": "1", "ready": true, "trouble": null, "commercial": true}, {"id": "../odd", "name": "x", "ready": true}, {"id": "off", "name": "Off", "version": "1", "ready": false, "trouble": "Sign in first."}]);
        }
        let (status, said) = helper.post("heartbeat", beat).await?;
        ensure!(status == 200 && said["protocol"] == 3 && said["suggested"].as_array().is_some_and(|all| all.iter().any(|one| one["id"] == "plain" && one["name"] == "Plain")), "{said}");
        Ok(helper)
    }

    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        let answer = self.web.post(format!("{}/{path}", self.at)).bearer_auth(self.token).json(&body).send().await?;
        let status = answer.status().as_u16();
        Ok((status, serde_json::from_slice(&answer.bytes().await?).unwrap_or_default()))
    }

    /// Waits for a question.
    async fn question(&self) -> Result<Value> {
        for _ in 0..3 {
            let (_, said) = self.post("wait", json!({})).await?;
            if let Some(question) = said["questions"].get(0) { return Ok(question.clone()); }
        }
        anyhow::bail!("no question")
    }

    async fn offers(&self, question: &Value, title: &str, quality: &str) -> Result<()> {
        let offer = json!({"plugin": "rare", "item": "r/1", "title": title, "artist": "Paper Lanterns", "album": null, "seconds": SECONDS, "isrc": null, "quality": serde_json::from_str::<Value>(quality)?});
        ensure!(self.post("answers", json!({"id": question["id"], "offers": [offer], "missing": [], "later": []})).await?.0 == 204);
        Ok(())
    }

    /// The job that follows a taken offer.
    async fn job(&self) -> Result<Value> {
        for _ in 0..3 {
            if self.post("wait", json!({})).await?.1["job"] == true {
                return Ok(self.post("claim", json!({"kinds": ["acquisition"]})).await?.1["job"].clone());
            }
        }
        anyhow::bail!("no job")
    }

    async fn upload(&self, job: &Value, audio: Vec<u8>) -> Result<u16> {
        let (id, lease) = (job["jobId"].as_str().context("a job")?, job["leaseId"].as_str().context("a lease")?);
        ensure!(self.post(&format!("jobs/{id}/progress"), json!({"leaseId": lease, "phase": "downloading", "progress": 0.5})).await?.0 == 200);
        Ok(self.web.put(format!("{}/jobs/{id}/audio?leaseId={lease}", self.at)).bearer_auth(self.token).body(audio).send().await?.status().as_u16())
    }
}

#[tokio::test]
async fn a_volunteers_plugin_competes_by_the_same_rules() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let world = world(&[&plain]).await?;
    std::env::set_var("MINT_VOLUNTEER_STAGING_DIR", staging()?);
    let helper = Helper::new(&world, 11, "mw_one", 3).await?;
    let track = world.request(1, "program:plain").await?;
    let listens = async { helper.post("wait", json!({})).await };
    let fetches = async {
        // Nobody who doesn't listen is asked, so the program has to be there first.
        for _ in 0..100 { if volunteers::questions::listens(&uuid(11).to_string()) { break; } tokio::time::sleep(Duration::from_millis(20)).await; }
        songs::run_now(&world.state, track).await;
    };
    let helps = async {
        let (_, said) = listens.await?;
        let question = said["questions"][0].clone();
        ensure!(question["song"]["title"] == "Night Bus" && question["song"]["seconds"] == SECONDS && question["plugins"] == json!(["rare"]) && question["exact"] == json!([]) && question["expiresInMs"].as_u64().is_some_and(|ms| ms <= 2000), "{question}");
        ensure!(!question.to_string().contains("ada"), "it never says who asked");
        helper.offers(&question, "Night Bus", FLAC).await?;
        let job = helper.job().await?;
        ensure!(job["kind"] == "fetch" && job["plugin"] == "rare" && job["item"] == "r/1" && job["maxBytes"].is_number() && job["videoId"].is_null(), "{job}");
        ensure!(helper.upload(&job, sounds.flac.clone()).await? == 200);
        anyhow::Ok(())
    };
    let (_, helped) = tokio::join!(fetches, helps);
    helped?;
    ensure!(world.file(track).await?.1.as_deref() == Some("flac"));
    let (mine, theirs) = (world.why("ada", track).await?, world.why("root", track).await?);
    ensure!(mine["offers"][1]["volunteer"] == true && mine["offers"][1]["computer"].is_null() && mine["offers"][1]["taken"] == true && !mine.to_string().contains("Computer 11"), "{mine}");
    ensure!(theirs["offers"][1]["computer"] == "Computer 11" && theirs["reason"].as_str().is_some_and(|reason| reason.starts_with("Rare on a volunteer’s computer")), "{theirs}");
    let (_, workers) = ask(world.port, Some("root"), "GET", "/api/admin/workers", None).await?;
    let row = &workers["workers"][0];
    ensure!(row["protocol"] == 3 && row["plugins"].as_array().is_some_and(|all| all.len() == 2 && all[1]["trouble"] == "Sign in first."), "{row}");
    let (_, sources) = ask(world.port, Some("ada"), "GET", "/api/sources", None).await?;
    ensure!(sources["sources"].as_array().is_some_and(|all| all.iter().any(|one| one["id"] == "program:rare" && one["here"] == false && one["volunteers"] == 1)), "{sources}");
    // In the Versions sheet it is one plugin, also when a volunteer offers the same one that this server got the song from.
    sqlx::query("UPDATE song_choices SET worker_id=NULL").execute(&world.db).await?;
    // What the volunteer said when the song was fetched still counts.
    let path = format!("/api/sources/songs/{track}/versions");
    ensure!(volunteers::questions::listens(&uuid(11).to_string()));
    let mut sheet = Value::Null;
    for _ in 0..100 {
        sheet = ask(world.port, Some("ada"), "GET", &path, None).await?.1;
        if sheet["askingDone"] == true { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let rare: Vec<&Value> = sheet["versions"].as_array().context("versions")?.iter().filter(|row| row["source"] == "program:rare").collect();
    ensure!(sheet["askingDone"] == true && rare.len() == 1 && rare[0]["state"] == "playing" && rare[0]["name"] == "Rare", "{sheet}");
    Ok(())
}

#[tokio::test]
async fn a_volunteer_who_lies_leaves_or_cant_help_costs_nothing() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let world = world(&[&plain]).await?;
    std::env::set_var("MINT_VOLUNTEER_STAGING_DIR", staging()?);
    let helper = Helper::new(&world, 21, "mw_two", 3).await?;
    // Otherwise the quick one here would win as soon as Mint knows how quick it is.
    world.set(json!({"mode": "best"})).await?;
    let track = world.request(1, "program:plain").await?;
    let again = || async {
        sqlx::query("UPDATE tracks SET stage='queued',file_path=NULL WHERE id=$1").bind(track).execute(&world.db).await?;
        anyhow::Ok(())
    };
    let listens = || async { for _ in 0..200 { if volunteers::questions::listens(&uuid(21).to_string()) { break; } tokio::time::sleep(Duration::from_millis(20)).await; } };
    let fetch = || async { listens().await; let begun = std::time::Instant::now(); songs::run_now(&world.state, track).await; begun.elapsed() };

    // Another version is no offer, and "not here" is an answer that nobody waits for.
    let (took, done) = tokio::join!(fetch(), async { let question = helper.question().await?; helper.offers(&question, "Night Bus (Live)", FLAC).await });
    done?;
    println!("a volunteer who has another version: {took:?}");
    ensure!(world.file(track).await?.1.as_deref() == Some("mp3") && took < Duration::from_secs(2), "{took:?}");
    ensure!(world.why("ada", track).await?["offers"][1]["answer"] == "no");

    // A file that isn't the song: the length is wrong.
    ask::forget(track, uuid(21));
    again().await?;
    let short = noise(&dir.0, "c.flac", &["-t", "0.5"]);
    let (_, done) = tokio::join!(fetch(), async {
        let question = helper.question().await?;
        helper.offers(&question, "Night Bus", FLAC).await?;
        let job = helper.job().await?;
        ensure!(helper.upload(&job, short).await? == 200);
        anyhow::Ok(())
    });
    done?;
    ensure!(world.file(track).await?.1.as_deref() == Some("mp3") && world.why("ada", track).await?["offers"][1]["answer"] == "failed", "{:?} {}", world.file(track).await?, world.why("root", track).await?);

    // One who promises a song and is gone.
    ask::forget(track, uuid(21));
    again().await?;
    let (took, done) = tokio::join!(fetch(), async { let question = helper.question().await?; helper.offers(&question, "Night Bus", FLAC).await });
    done?;
    println!("a volunteer who leaves: {took:?}");
    ensure!(world.file(track).await?.1.as_deref() == Some("mp3") && took < Duration::from_secs(9), "{took:?}");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM volunteer_tasks WHERE status IN ('open','claimed')").fetch_one(&world.db).await?;
    ensure!(left == 0);

    // "Not now" is remembered for as long as it was said.
    ask::forget(track, uuid(21));
    again().await?;
    let (_, done) = tokio::join!(fetch(), async {
        let question = helper.question().await?;
        ensure!(helper.post("answers", json!({"id": question["id"], "offers": [], "missing": [], "later": [{"plugin": "rare", "seconds": 600}]})).await?.0 == 204);
        anyhow::Ok(())
    });
    done?;
    ensure!(world.why("ada", track).await?["offers"][1]["answer"] == "later");
    again().await?;
    let took = fetch().await;
    ensure!(took < Duration::from_secs(2) && world.why("ada", track).await?["offers"][1]["answer"] == "later", "{took:?}");
    ask::forget(track, uuid(21));
    Ok(())
}

#[tokio::test]
async fn older_volunteer_programs_work_as_before_and_never_get_a_plugins_song() -> Result<()> {
    let plain = shop("plain", "Plain", "Night Bus", MP3, b"").await;
    let world = world(&[&plain]).await?;
    let (old, new) = (Helper::new(&world, 31, "mw_old", 2).await?, Helper::new(&world, 32, "mw_new", 3).await?);
    let track = world.request(1, "program:plain").await?;
    ensure!(volunteer::eligible_acquisition_workers(&world.db).await? == 0, "nobody waits for one that doesn't ask for work");
    sqlx::query("INSERT INTO volunteer_tasks(track_id,worker_id,plugin,item_id,title,artist) VALUES($1,$2,'rare','1','a','b')").bind(track).bind(uuid(32)).execute(&world.db).await?;
    let claim = json!({"kinds": ["acquisition"]});
    ensure!(old.post("claim", claim.clone()).await?.1["job"].is_null());
    ensure!(volunteer::eligible_acquisition_workers(&world.db).await? == 1);
    sqlx::query("INSERT INTO volunteer_tasks(track_id,video_id,title,artist) VALUES($1,'fixture_001','a','b')").bind(track).execute(&world.db).await?;
    let job = new.post("claim", claim.clone()).await?.1["job"].clone();
    ensure!(job["kind"] == "fetch", "{job}");
    // What it gives back isn't for anybody else.
    ensure!(new.post(&format!("jobs/{}/fail", job["jobId"].as_str().unwrap_or_default()), json!({"leaseId": job["leaseId"], "error": "Gone", "release": true, "code": "missing"})).await?.0 == 200);
    ensure!(new.post("claim", claim.clone()).await?.1["job"].is_null(), "a video is for older programs");
    let job = old.post("claim", claim).await?.1["job"].clone();
    ensure!(job["kind"] == "acquisition" && job["videoId"] == "fixture_001" && job["plugin"].is_null(), "{job}");
    ensure!(volunteer::eligible_acquisition_workers(&world.db).await? == 0, "it is busy");
    ensure!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM volunteer_tasks WHERE plugin IS NOT NULL AND status='failed'").fetch_one(&world.db).await? == 1);
    Ok(())
}

// One folder for all tests of this program, because the variable that names it is one for all too.
// ---- Clean songs and their explicit versions --------------------------------------------------------------------

/// The catalog, with these versions of Night Bus: id, title and whether it is explicit.
async fn catalog_of(versions: &[(&str, &str, bool)]) -> Result<(String, tokio::task::JoinHandle<std::io::Result<()>>)> {
    let rows: Vec<Value> = versions.iter().map(|(id, title, explicit)| json!({"source": "ytmusic", "kind": "song", "provider_id": id, "video_id": id, "audio_verified": true,
        "music_video_type": "MUSIC_VIDEO_TYPE_ATV", "title": title, "artist": "Paper Lanterns", "album": "Small Hours", "duration_seconds": SECONDS, "artist_ids": ["UC0000000000000000000000"], "explicit": explicit})).collect();
    let page = json!({"has_more": false, "results": rows});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let app = Router::new().fallback(move || { let page = page.clone(); async move { Json(page) } });
    Ok((origin, tokio::spawn(async move { axum::serve(listener, app).await })))
}

/// A clean song of the catalog, and a source that doesn't say whether its copy is explicit.
async fn clean_song_and_cloudbox(world: &World) -> Result<(Wanted, Source, Heard)> {
    let wanted = Wanted { source: "program:youtube".into(), item: "fixture_001".into(), explicit: Some(false), ..wanted("Night Bus", SECONDS) };
    let plugin = plugins::supply::all(&world.state).await.into_iter().find(|plugin| plugin.key() == "program:cloudbox").context("cloudbox")?;
    let heard = plugin.offer(&world.db, &wanted, None, Highest::Any).await;
    let source = Source { key: plugin.key().to_owned(), name: plugin.name().to_owned(), who: ask::Who::Plugin(Box::new(plugin)), item: None, highest: Highest::Any };
    Ok((wanted, source, heard))
}

#[tokio::test]
async fn a_source_that_doesnt_say_competes_for_a_song_with_a_single_version() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let cloudbox = shop("cloudbox", "CloudBox", "Night Bus", FLAC, &sounds.flac).await;
    let world = world(&[&cloudbox]).await?;
    let (wanted, source, heard) = clean_song_and_cloudbox(&world).await?;
    ensure!(matches!(&heard, Heard::Yes(hit) if hit.single), "only if the song has a single version: {heard:?}");
    // The catalog has the song, its live version is explicit, the studio one isn't.
    let (origin, catalog) = catalog_of(&[("fixture_001", "Night Bus", false), ("fixture_003", "Night Bus (Live)", true)]).await?;
    ensure!(ask::single_at(&origin, &wanted).await);
    catalog.abort();
    ensure!(ask::single_at(&origin, &wanted).await, "what the catalog said is used again");
    let mut heard = Some(heard);
    ask::doubt(&mut heard, true);
    let (offers, answers) = super::heard(&wanted, &Pasts::default(), vec![(source, heard)]);
    ensure!(answers[0].answer == "yes" && offers.len() == 1, "{answers:?}");
    // Against the catalog's own copy, the lossless one wins.
    let own = choose::Offer { source: wanted.source.clone(), name: "Demo".into(), volunteer: None, item: wanted.item.clone(), seconds: SECONDS,
        quality: Quality { codec: Some("opus".into()), lossless: Some(false), bitrate: Some(130), ..Quality::default() }, past: Past::default(), asked: true };
    let all = [own, offers[0].clone()];
    let choice = choose::choose(&all, &Rules { mode: Mode::Best, highest: Highest::Any, order: Vec::new() }).context("a choice")?;
    ensure!(all[choice.order[0]].source == "program:cloudbox", "{}", choice.reason);
    Ok(())
}

#[tokio::test]
async fn a_clean_only_member_never_gets_an_unmarked_copy_of_a_song_with_an_explicit_version() -> Result<()> {
    let dir = tempfolder()?;
    let sounds = Sounds::new(&dir.0);
    let cloudbox = shop("cloudbox", "CloudBox", "Night Bus", FLAC, &sounds.flac).await;
    let plain = shop("plain", "Plain", "Night Bus", MP3, &sounds.mp3).await;
    let world = world(&[&cloudbox, &plain]).await?;
    // The catalog's song has an explicit version of the same name and length.
    let (wanted, _, heard) = clean_song_and_cloudbox(&world).await?;
    let (origin, catalog) = catalog_of(&[("fixture_002", "Night Bus", true), ("fixture_001", "Night Bus", false)]).await?;
    ensure!(!ask::single_at(&origin, &wanted).await);
    catalog.abort();
    let mut heard = Some(heard);
    ask::doubt(&mut heard, false);
    ensure!(heard == Some(Heard::No), "{heard:?}");
    // Nor where the catalog can't tell.
    ensure!(!ask::single_at("http://127.0.0.1:9", &wanted).await);
    // A plugin's song that a clean-only member has stays clean, and nobody can tell whether it has an explicit version.
    sqlx::query("UPDATE users SET clean_only=true WHERE id=$1").bind(uuid(1)).execute(&world.db).await?;
    let track = world.request(1, "program:plain").await?;
    let (.., wanted) = plugins::supply::wanted(&world.state, track).await.context("the song")?;
    ensure!(wanted.explicit == Some(false));
    let plan = plan(&world.state, &wanted).await.context("a plan")?;
    let said = plan.answers.iter().find(|answer| answer.source == "program:cloudbox").context("cloudbox was asked")?;
    ensure!(said.answer == "no" && plan.offers.iter().all(|offer| offer.source != "program:cloudbox"), "{:?}", plan.answers);
    Ok(())
}

fn staging() -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!("mint-staging-{}", std::process::id()));
    std::fs::create_dir_all(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

// ---- Around it -------------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_downloading_plugin_is_a_source_for_other_plugins_songs() -> Result<()> {
    let page = json!({"has_more": false, "results": [{"source": "ytmusic", "kind": "song", "provider_id": "fixture_001", "video_id": "fixture_001", "audio_verified": true, "music_video_type": "MUSIC_VIDEO_TYPE_ATV",
        "title": "Night Bus", "artist": "Paper Lanterns", "album": "Small Hours", "duration_seconds": SECONDS, "artist_ids": ["UC0000000000000000000000"]}]});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let app = Router::new().fallback(move || { let page = page.clone(); async move { Json(page) } });
    let catalog = tokio::spawn(async move { axum::serve(listener, app).await });
    let fake = Fake::start().await;
    fake.on_download(|_| Ok(mint_plugin::fake::Served::audio(vec![1; 96_000], "opus")));
    let Heard::Yes(hit) = ask::look_up(&fake.downloader(), &origin, &wanted("Night Bus", SECONDS)).await else { anyhow::bail!("it has the song") };
    ensure!(hit.item == "fixture_001" && hit.quality.codec.as_deref() == Some("opus") && hit.quality.lossless == Some(false) && hit.quality.bytes == Some(96_000), "{hit:?}");
    ensure!(ask::look_up(&fake.downloader(), &origin, &wanted("Night Bus (Live)", SECONDS)).await == Heard::No);
    catalog.abort();
    ensure!(ask::look_up(&fake.downloader(), "http://127.0.0.1:9", &wanted("Night Bus", SECONDS)).await == Heard::Failed, "a catalog that is down didn't say no");
    Ok(())
}

#[tokio::test]
async fn pictures_get_a_second_chance_and_programs_are_listed() -> Result<()> {
    let fails = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let left = fails.clone();
    let fake = Fake::catalog("plain", "Plain").await;
    fake.on_catalog(move |path| match path {
        "manifest.json" => Told::Json(json!({"id": "plain", "name": "Plain", "version": "1", "resources": ["catalog"], "catalogs": [{"type": "album", "id": "new", "name": "New"}]})),
        "catalog/album/new.json" => Told::Json(json!({"metas": [{"id": "a", "name": "A", "poster": "cover.png"}, {"id": "b", "name": "B", "poster": "none.png"}]})),
        // An answer that is too large is trouble, not a missing picture.
        "cover.png" if left.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1)).is_ok() => Told::File("image/png", vec![0; mint_plugin::catalog::MAX_PICTURE + 1]),
        "cover.png" => Told::File("image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\0IEND\xaeB`\x82".to_vec()),
        _ => Told::Missing,
    });
    let world = world(&[&fake]).await?;
    let (_, home) = ask(world.port, Some("ada"), "GET", "/api/music/home", None).await?;
    let shelf = home["shelves"].as_array().context("shelves")?.iter().find(|shelf| shelf["title"] == "New").context("the shelf")?;
    let (cover, none) = (shelf["items"][0]["imageUrl"].as_str().context("a cover")?, shelf["items"][1]["imageUrl"].as_str().context("an address")?);
    fails.store(2, Ordering::Relaxed);
    ensure!(raw_status(world.port, cover).await? == 503, "it may be there in a moment");
    ensure!(raw_status(world.port, none).await? == 404);
    fails.store(1, Ordering::Relaxed);
    ensure!(raw_status(world.port, cover).await? == 200, "tried once more");
    let asked = fake.count("cover.png");
    ensure!(raw_status(world.port, cover).await? == 200 && fake.count("cover.png") == asked, "and kept");

    // One that downloads for the catalog has no row of its own.
    let (_, before) = ask(world.port, Some("root"), "GET", "/api/admin/plugins", None).await?;
    ensure!(before["plugins"].as_array().is_some_and(|all| all.len() == 1), "{before}");
    let mut state = world.state.clone();
    let helper = Fake::start().await;
    state.programs = Arc::new(vec![fake.plugin(), helper.plugin()].into());
    let (_server, port) = serve(state).await?;
    let (_, list) = ask(port, Some("root"), "GET", "/api/admin/plugins", None).await?;
    let one = &list["plugins"][1];
    ensure!(one["name"] == "Fake" && one["managed"] == "launcher" && one["program"] == true && one["enabled"] == true && one["version"].is_string() && one["resources"] == json!(["music", "download", "video"]) && one["trouble"].is_null(), "{list}");
    Ok(())
}

#[tokio::test]
async fn only_a_sound_that_breaks_off_was_compressed_before() -> Result<()> {
    let scratch = tempfolder()?;
    for (name, filter, depth, lossless) in [
        ("loud", "anull", "s16", true),
        ("quiet", "volume=-60dB", "s32", true),
        ("old", "lowpass=f=3000", "s16", true),
        ("mp3", "firequalizer=gain='if(lt(f,16000),0,-INF)'", "s16", false),
        ("low", "firequalizer=gain='if(lt(f,11000),0,-INF)'", "s16", false),
    ] {
        noise(&scratch.0, &format!("{name}.flac"), &["-af", filter, "-sample_fmt", depth]);
        let found = acquisition::inspect(std::fs::File::open(scratch.0.join(format!("{name}.flac")))?).await;
        assert_eq!(found.and_then(|found| found.lossless), Some(lossless), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn the_front_page_says_what_works_but_never_who_brings_the_music() -> Result<()> {
    let free = shop("free-music", "Free music", "Night Bus", MP3, &[]).await;
    let freely = world(&[&free]).await?;
    let (status, home) = ask(freely.port, None, "GET", "/api/public/home", None).await?;
    ensure!(status == 200 && home["can"]["free"] == true && home["can"]["stations"].is_boolean() && home["can"]["mix"].is_boolean(), "{home}");
    ensure!(home["can"]["android"].is_boolean() && home["can"]["windows"].is_boolean(), "{home}");
    ensure!(!home.to_string().contains("Free music") && !home.to_string().contains("free-music"), "{home}");
    let other = shop("demo", "Demo", "Night Bus", MP3, &[]).await;
    let other = world(&[&other]).await?;
    let (_, home) = ask(other.port, None, "GET", "/api/public/home", None).await?;
    ensure!(home["can"]["free"] == false && !home.to_string().contains("Demo"), "{home}");
    Ok(())
}

#[path = "versions_tests.rs"]
mod versions_tests;
