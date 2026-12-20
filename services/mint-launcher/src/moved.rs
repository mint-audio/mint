//! Parts of Mint that became plugins: singing along (`karaoke`), mixes (`mix`), which needs the former, the DJ (`dj`), and bringing music
//! over from Spotify (`spotify`). A server that used one before gets the plugin with the
//! update, before the new release starts, and the plugin carries on with what was there: the chosen way, its large files
//! and everything it made. A server that didn't use it just no longer has it. Whether the DJ was used was never written down,
//! so every server that updates gets that one.
//!
//! Files move on the same disk. A link stays at the old place for as long as there is a release that looks there, so
//! going back still works. `config/moved` remembers what is done, so that nothing comes back that somebody removed.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::config::{Settings, Sing};
use crate::deps::which_native;
use crate::paths::{self, Home};
use crate::report::Reporter;
use crate::services::{Ctx, Svc};
use crate::{installs, sources};

pub const KARAOKE: &str = "karaoke";
pub const MIX: &str = "mix";
pub const DJ: &str = "dj";
pub const SPOTIFY: &str = "spotify";

/// What an update does for one of them.
struct Part {
    plugin: &'static str,
    name: &'static str,
    /// Whether this server may have used it, which can be told at any time.
    maybe: fn(&Ctx) -> bool,
    /// Whether it did.
    used: fn(&Ctx, &Reporter) -> Result<bool>,
    /// Folders, from where they were to where the plugin looks, below the folder of this Mint.
    folders: &'static [(&'static str, &'static str)],
}

fn sang(ctx: &Ctx) -> bool { ctx.settings.features.sing != Sing::Basic }

/// Whether there can be mixes: a server that runs its first release has none.
fn has_a_past(ctx: &Ctx) -> bool { ctx.home.previous_release().is_some() && ctx.home.postgres_data().is_dir() }

/// Whether somebody brought music over from Spotify, or an administrator set it up for signing in.
fn imported(ctx: &Ctx, reporter: &Reporter) -> Result<bool> {
    if !has_a_past(ctx) {
        return Ok(false);
    }
    if ["SPOTIFY_CLIENT_ID", "SPOTIFY_CLIENT_SECRET"].iter().all(|key| !ctx.secrets.get(key).is_empty()) {
        return Ok(true);
    }
    ctx.start(Svc::Postgres, reporter)?;
    let one = |sql: &str| ctx.psql("mint", sql).map(|said| said.trim() == "t").context("cannot see whether there are imports");
    Ok(one("SELECT to_regclass('public.spotify_settings') IS NOT NULL")? && one("SELECT EXISTS(SELECT FROM spotify_settings) OR EXISTS(SELECT FROM spotify_imports WHERE provider='spotify' AND status<>'cancelled')")?)
}

/// Whether somebody has a mix. They are in the database, which has to run for that.
fn mixed(ctx: &Ctx, reporter: &Reporter) -> Result<bool> {
    if !has_a_past(ctx) {
        return Ok(false);
    }
    ctx.start(Svc::Postgres, reporter)?;
    let one = |sql: &str| ctx.psql("mint", sql).map(|said| said.trim() == "t").context("cannot see whether there are mixes");
    Ok(one("SELECT to_regclass('public.music_mixes') IS NOT NULL")? && one("SELECT EXISTS(SELECT FROM music_mixes)")?)
}

/// Mix comes first, as its folder holds one that goes to the other.
const PARTS: [Part; 4] = [
    Part {
        plugin: MIX,
        name: "Mix",
        maybe: has_a_past,
        used: mixed,
        folders: &[("cache/mix", "cache/plugins/mix/mixes")],
    },
    Part {
        plugin: KARAOKE,
        name: "Singing along",
        maybe: |ctx| sang(ctx) || has_a_past(ctx),
        // Mixes are made of what it takes apart.
        used: |ctx, reporter| Ok(sang(ctx) || mixed(ctx, reporter)?),
        folders: &[
            ("tools/sing/demucs", "tools/packs/karaoke/demucs"),
            ("tools/sing/roformer", "tools/packs/karaoke/roformer"),
            ("cache/sing", "cache/plugins/karaoke/sing"),
            ("cache/mix/parts", "cache/plugins/karaoke/parts"),
        ],
    },
    // It asks Mint for its settings, and the apps for what they remember, when it first runs.
    Part { plugin: DJ, name: "The DJ", maybe: has_a_past, used: |ctx, _| Ok(has_a_past(ctx)), folders: &[] },
    // It gets what was set up for it from Mint when it first runs.
    Part { plugin: SPOTIFY, name: "Bringing music over from Spotify", maybe: has_a_past, used: imported, folders: &[] },
];

/// What is done, by plugin.
#[derive(Debug, Default, Deserialize, Serialize)]
struct Moved(std::collections::BTreeMap<String, Done>);

#[derive(Debug, Default, Deserialize, Serialize)]
struct Done {
    /// The release before, which still looks for its files in the old places.
    #[serde(default)]
    before: Option<String>,
}

fn read(home: &Home) -> Moved {
    std::fs::read(home.moved()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn write(home: &Home, moved: &Moved) -> Result<()> {
    Ok(paths::write_private(&home.moved(), &serde_json::to_vec(moved)?, 0o600)?)
}

fn name_of(release: Option<PathBuf>) -> Option<String> {
    Some(release?.file_name()?.to_str()?.to_owned())
}

/// What the settings of a plugin are until somebody changes them there.
pub fn first(settings: &Settings, plugin: &str) -> Map<String, Value> {
    let way = match settings.features.sing {
        Sing::Basic => return Map::new(),
        Sing::Demucs => "demucs",
        Sing::Roformer => "roformer",
    };
    if plugin == KARAOKE { Map::from_iter([("way".into(), json!(way))]) } else { Map::new() }
}

/// What a release from before needs to find its files, should somebody go back to one.
pub fn env(home: &Home, release: &Path, ffmpeg: Option<&Path>, chosen: Sing) -> Vec<(String, String)> {
    let model = match chosen {
        Sing::Basic => return vec![],
        Sing::Demucs => "demucs",
        Sing::Roformer => "roformer",
    };
    let pack = home.tools().join("sing").join(model);
    if !pack.is_dir() {
        return vec![];
    }
    let ffmpeg = ffmpeg.map_or_else(|| PathBuf::from("ffmpeg"), Path::to_path_buf);
    [
        ("MINT_SING", PathBuf::from(model)),
        ("MINT_SING_PACK", pack),
        ("MINT_SING_PROGRAM", release.join("bin/mint-media")),
        ("MINT_SING_DIR", home.sing()),
        ("MINT_SING_FFMPEG", ffmpeg),
    ]
    .map(|(key, value)| (key.to_string(), value.display().to_string()))
    .into()
}

/// Before a release starts that no longer has these parts. An error means that this server would lose something it uses,
/// so an update goes back to the release before. The caller holds the operations lock, and Mint is stopped.
pub fn bring(ctx: &Ctx, reporter: &Reporter) -> Result<()> {
    let home = &ctx.home;
    let mut moved = read(home);
    let (now, before) = (name_of(home.current_release()), name_of(home.previous_release()));
    // What is inside of another one's folder first.
    for part in PARTS.iter().rev() {
        if moved.0.get(part.plugin).is_some_and(|done| done.before.is_none() || (done.before != now && done.before != before)) {
            part.unlink(home);
        }
    }
    let left: Vec<&Part> = PARTS.iter().filter(|part| !moved.0.contains_key(part.plugin)).collect();
    let mut used = Vec::new();
    // Everything is fetched before anything moves.
    for part in &left {
        if !(part.used)(ctx, reporter)? {
            if home.previous_release().is_some() {
                reporter.line(format!("{} is a plugin now, and this server doesn't have it. To add it: mint plugins install {}", part.name, part.plugin));
            }
            continue;
        }
        if installs::version(home, part.plugin).is_none() {
            reporter.step(format!("{} is a plugin now; getting it", part.name));
            get(ctx, part.plugin, reporter).with_context(|| format!("{} is a plugin now, and this server uses it, but the plugin can't be installed", part.name))?;
        }
        used.push(part);
    }
    for part in used {
        part.take_over(home).with_context(|| format!("{} can't take over its files", part.name))?;
        reporter.line(format!("{} goes on as the plugin {}, with everything that was there. Its settings are in the browser now, under Plugins.", part.name, part.plugin));
    }
    if !left.is_empty() {
        moved.0.extend(left.iter().map(|part| (part.plugin.to_owned(), Done { before: before.clone() })));
        write(home, &moved)?;
    }
    Ok(())
}

/// A Mint that begins with this release never had these parts.
pub fn begin(home: &Home) {
    if home.previous_release().is_none() && !home.moved().exists() {
        let none = PARTS.iter().map(|part| (part.plugin.to_owned(), Done::default())).collect();
        let _ = write(home, &Moved(none));
    }
}

/// Whether [`bring`] has something to fetch or to move.
pub fn due(ctx: &Ctx) -> bool {
    let moved = read(&ctx.home);
    PARTS.iter().any(|part| !moved.0.contains_key(part.plugin) && (part.maybe)(ctx))
}

/// Installs it from the source of this project and from no other.
fn get(ctx: &Ctx, plugin: &str, reporter: &Reporter) -> Result<()> {
    let curl = ctx.tools.curl.clone().or_else(|| which_native("curl"));
    let source = sources::official(&ctx.home, curl.as_deref())?;
    let key = source.key.clone();
    let answers = sources::ask(vec![source], curl.as_deref());
    sources::note(&ctx.home, &answers)?;
    let fetched = installs::find(&answers, plugin, Some(&key), None)?.fetch(ctx, reporter)?;
    installs::install(ctx, fetched, reporter)
}

impl Part {
    fn take_over(&self, home: &Home) -> Result<()> {
        for (old, new) in self.folders {
            let (from, to) = (home.join(old), home.join(new));
            let is_there = from.is_dir() && !from.is_symlink();
            if is_there && to.is_dir() && std::fs::read_dir(&to)?.next().is_none() {
                std::fs::remove_dir(&to)?;
            }
            if is_there && !to.exists() {
                std::fs::create_dir_all(to.parent().context("a folder")?)?;
                std::fs::rename(&from, &to).with_context(|| format!("cannot move {}", from.display()))?;
            }
            if to.is_dir() && !from.exists() && !from.is_symlink() {
                let folder = from.parent().context("a folder")?;
                std::fs::create_dir_all(folder)?;
                // The folder it is in can be a link itself.
                let (folder, root) = (folder.canonicalize()?, home.root.canonicalize()?);
                let up: PathBuf = folder.strip_prefix(&root).context("a folder of this Mint")?.components().map(|_| "..").collect();
                std::os::unix::fs::symlink(up.join(new), &from)?;
            }
        }
        Ok(())
    }

    /// No release looks there any more.
    fn unlink(&self, home: &Home) {
        for (old, _) in self.folders {
            let old = home.join(old);
            if old.is_symlink() {
                let _ = std::fs::remove_file(old);
            }
        }
        let _ = std::fs::remove_dir(home.tools().join("sing"));
    }
}

/// The folders of a feature that mintd and its own program get to know.
pub fn packs(home: &Home, plugin: &str) -> PathBuf {
    home.tools().join("packs").join(plugin)
}

/// Where a feature asks Mint. Only this user can open anything in that folder.
pub fn host(home: &Home, plugin: &str) -> Result<PathBuf> {
    let folder = home.run().join("plugins");
    std::fs::create_dir_all(&folder).and_then(|()| paths::set_mode(&folder, 0o700)).with_context(|| format!("cannot use {}", folder.display()))?;
    Ok(folder.join(format!("{plugin}.sock")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installs::tests::{good, running, BAD};
    use crate::source_build::{build, Job};
    use crate::sources::tests::OFFICIAL_ONE;
    use std::sync::mpsc::channel;

    /// A folder that passes for this project's source, with plugins that run or not.
    fn offer(at: &Path, version: &str, program: &[u8]) {
        let dirs = [(KARAOKE, "Karaoke"), (MIX, "Mix"), (DJ, "DJ"), (SPOTIFY, "Spotify")].map(|(id, name)| {
            let dir = at.join(id);
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            let json = json!({"id": id, "name": name, "version": version, "protocol": 2, "maker": "Mint", "description": "Sing along.",
                "does": ["music", "feature"], "runs_for": ["plugins"], "program": id, "feature": {"contract": 1}});
            std::fs::write(dir.join("plugin.json"), json.to_string()).unwrap();
            std::fs::write(dir.join("bin").join(id), program).unwrap();
            dir
        });
        let job = Job { folder: &at.join("source"), plugins: &dirs, name: Some("Mint".into()), description: None, cargo: None, key: at.join("key") };
        let key = build(&job, &Reporter::Quiet).unwrap().key;
        OFFICIAL_ONE.set(Some(format!("{} {key}", at.join("source").display())));
    }

    fn release(home: &Home, name: &str) {
        std::fs::create_dir_all(home.releases().join(name)).unwrap();
        if let Some(now) = name_of(home.current_release()) {
            paths::switch_symlink(&home.previous(), &Path::new("releases").join(now)).unwrap();
        }
        paths::switch_symlink(&home.current(), &Path::new("releases").join(name)).unwrap();
    }

    fn during(act: impl FnOnce(&Reporter)) -> String {
        let (send, receive) = channel();
        act(&Reporter::Channel(send));
        receive.try_iter().map(|line| format!("{line:?}\n")).collect()
    }

    #[test]
    fn a_server_that_sings_gets_the_plugin_and_keeps_everything() {
        let mut mint = running("moved");
        mint.0.settings.features.sing = Sing::Roformer;
        mint.0.settings.save(&mint.0.home).unwrap();
        let home = mint.0.home.clone();
        let at = home.join("maker");
        for (file, text) in [("tools/sing/roformer/ready", "adc"), ("tools/sing/roformer/lib/a.so", "lib"), ("cache/sing/one.ogg", "one"), ("cache/mix/parts/two.ogg", "two"), ("cache/mix/three.m4a", "three")] {
            std::fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
            std::fs::write(home.join(file), text).unwrap();
        }
        release(&home, "old");
        release(&home, "new");

        // Without the plugin nothing is touched, so the release before can go on.
        OFFICIAL_ONE.set(None);
        assert!(due(&mint.0));
        let error = format!("{:#}", bring(&mint.0, &Reporter::Quiet).unwrap_err());
        assert!(error.contains("can't be installed") && error.contains("doesn't know"), "{error}");
        offer(&at, "0.9.0", BAD);
        assert!(format!("{:#}", bring(&mint.0, &Reporter::Quiet).unwrap_err()).contains("doesn't work here"));
        assert!(!home.join("cache/sing").is_symlink() && !home.moved().exists() && installs::version(&home, KARAOKE).is_none());

        offer(&at, "1.0.0", &good("1.0.0"));
        let said = during(|reporter| bring(&mint.0, reporter).unwrap());
        assert!(said.contains("goes on as the plugin karaoke"), "{said}");
        assert_eq!(installs::version(&home, KARAOKE).as_deref(), Some("1.0.0"));
        for (file, text) in [("tools/packs/karaoke/roformer/lib/a.so", "lib"), ("cache/plugins/karaoke/sing/one.ogg", "one"), ("cache/plugins/karaoke/parts/two.ogg", "two"), ("cache/mix/three.m4a", "three"),
            // The release before still finds them.
            ("tools/sing/roformer/ready", "adc"), ("cache/sing/one.ogg", "one"), ("cache/mix/parts/two.ogg", "two")] {
            assert_eq!(std::fs::read_to_string(home.join(file)).unwrap(), text, "{file}");
        }
        assert!(home.join("cache/sing").is_symlink() && !home.join("tools/sing/demucs").exists());
        assert_eq!(first(&mint.0.settings, KARAOKE), Map::from_iter([("way".into(), json!("roformer"))]));
        assert!(env(&home, Path::new("/r"), None, Sing::Roformer).iter().any(|(key, value)| key == "MINT_SING_PACK" && value.ends_with("tools/sing/roformer")));

        // Again, and after somebody removed it: nothing comes back.
        assert!(!due(&mint.0));
        bring(&mint.0, &Reporter::Quiet).unwrap();
        assert!(home.join("cache/sing").is_symlink());
        installs::remove(&mint.0, KARAOKE, &Reporter::Quiet).unwrap();
        assert!(!home.join("tools/packs/karaoke").exists() && !home.join("cache/plugins/karaoke").exists());
        bring(&mint.0, &Reporter::Quiet).unwrap();
        assert!(installs::version(&home, KARAOKE).is_none());
        // Two releases later nobody looks in the old places.
        release(&home, "newer");
        bring(&mint.0, &Reporter::Quiet).unwrap();
        assert!(!home.join("cache/sing").is_symlink() && !home.join("tools/sing").exists() && home.join("cache/mix/three.m4a").exists());
        assert!(env(&home, Path::new("/r"), None, Sing::Roformer).is_empty());
    }

    #[test]
    fn a_server_that_did_not_use_it_is_told_how_to_add_it() {
        let mint = running("moved-not");
        release(&mint.0.home, "old");
        release(&mint.0.home, "new");
        assert!(!due(&mint.0));
        let said = during(|reporter| bring(&mint.0, reporter).unwrap());
        assert!(said.contains("mint plugins install karaoke"), "{said}");
        assert!(during(|reporter| bring(&mint.0, reporter).unwrap()).is_empty(), "once is enough");
        assert!(installs::version(&mint.0.home, KARAOKE).is_none());
    }

    /// Nobody can tell whether the DJ was used, so every server that updates has it, also one that moved the others before.
    #[test]
    fn every_server_that_updates_keeps_the_dj_until_somebody_removes_it() {
        let mint = running("moved-dj");
        let home = &mint.0.home;
        std::fs::create_dir_all(home.postgres_data()).unwrap();
        write(home, &Moved([KARAOKE, MIX, SPOTIFY].map(|id| (id.to_owned(), Done::default())).into())).unwrap();
        assert!(!due(&mint.0), "its first release");
        paths::switch_symlink(&home.previous(), Path::new("releases/one")).unwrap();
        assert!(due(&mint.0));
        offer(&home.join("maker"), "1.0.0", &good("1.0.0"));
        let said = during(|reporter| bring(&mint.0, reporter).unwrap());
        assert!(said.contains("The DJ goes on as the plugin dj"), "{said}");
        assert!(installs::version(home, DJ).is_some() && installs::version(home, KARAOKE).is_none());
        installs::remove(&mint.0, DJ, &Reporter::Quiet).unwrap();
        release(home, "newer");
        bring(&mint.0, &Reporter::Quiet).unwrap();
        assert!(!due(&mint.0) && installs::version(home, DJ).is_none());
    }

    #[test]
    fn a_server_with_mixes_keeps_them_also_without_a_model() {
        let server = crate::backup::tests::Server::start("moved-mixes");
        let (ctx, home) = (&server.0, &server.0.home);
        ctx.psql("mint", "CREATE TABLE music_mixes(id int); CREATE TABLE spotify_settings(id text); CREATE TABLE spotify_imports(provider text, status text)").unwrap();
        for (file, text) in [("cache/mix/parts/two.ogg", "two"), ("cache/mix/three.m4a", "three")] {
            std::fs::create_dir_all(home.join(file).parent().unwrap()).unwrap();
            std::fs::write(home.join(file), text).unwrap();
        }
        assert!(!mixed(ctx, &Reporter::Quiet).unwrap() && !due(ctx), "its first release");
        release(home, "old");
        release(home, "new");
        assert!(due(ctx) && !mixed(ctx, &Reporter::Quiet).unwrap(), "nobody has one");
        ctx.psql("mint", "INSERT INTO music_mixes VALUES (1)").unwrap();
        ctx.psql("mint", "INSERT INTO spotify_imports VALUES ('list', 'done'), ('spotify', 'cancelled')").unwrap();
        assert!(!imported(ctx, &Reporter::Quiet).unwrap(), "nobody brought anything over from there");
        ctx.psql("mint", "INSERT INTO spotify_imports VALUES ('spotify', 'done')").unwrap();
        ctx.stop(Svc::Postgres, &Reporter::Quiet).unwrap();

        OFFICIAL_ONE.set(None);
        assert!(bring(ctx, &Reporter::Quiet).is_err() && !home.moved().exists(), "the release before goes on");
        offer(&home.join("maker"), "1.0.0", &good("1.0.0"));
        let said = during(|reporter| bring(ctx, reporter).unwrap());
        assert!(said.contains("goes on as the plugin dj") && said.contains("goes on as the plugin spotify") && said.contains("goes on as the plugin mix") && said.contains("goes on as the plugin karaoke"), "{said}");
        for (file, text) in [("cache/plugins/mix/mixes/three.m4a", "three"), ("cache/plugins/karaoke/parts/two.ogg", "two"),
            // The release before still finds them.
            ("cache/mix/three.m4a", "three"), ("cache/mix/parts/two.ogg", "two")] {
            assert_eq!(std::fs::read_to_string(home.join(file)).unwrap(), text, "{file}");
        }
        assert!([KARAOKE, MIX].iter().all(|id| installs::version(home, id).is_some()) && !due(ctx));
        release(home, "newer");
        bring(ctx, &Reporter::Quiet).unwrap();
        assert!(!home.join("cache/mix").is_symlink() && !home.join("cache/plugins/mix/mixes/parts").is_symlink() && home.join("cache/plugins/karaoke/parts/two.ogg").exists());
    }
}
