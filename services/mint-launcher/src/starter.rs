//! The plugin a new Mint starts with: free music, from a source every launcher knows
//! (`sources::built_in`). It is fetched once Mint runs, and tried again later while there is no
//! connection. `config/starter-plugin` remembers how far that is, so that it never comes back by
//! itself after somebody took it away, and servers from before never get it without asking.

use anyhow::{Context, Result};

use crate::deps::which_native;
use crate::installs::{self, Fetched};
use crate::paths::{self, Home};
use crate::proc;
use crate::report::Reporter;
use crate::services::Ctx;
use crate::sources::{self, Answer};

pub const ID: &str = "free-music";
pub const NAME: &str = "Free music";
const WANTED: &str = "wanted\n";
const DONE: &str = "done\n";

/// What its source answered, and the plugin. None: there is nothing left to install.
pub type Found = Option<(Answer, Fetched)>;

/// Whether this Mint has never run, so that it may be chosen what it begins with.
fn is_new(home: &Home) -> bool {
    !home.starter_plugin().exists() && !home.postgres_data().join("PG_VERSION").exists() && !home.plugin_list().exists()
}

/// Before the very first start: notes that the plugin is to be installed. Does nothing later on.
pub fn begin(ctx: &Ctx, reporter: &Reporter) {
    let Some(source) = sources::built_in().filter(|_| ctx.settings.features.plugins && is_new(&ctx.home)) else {
        return;
    };
    match write(&ctx.home, WANTED) {
        Ok(()) => reporter.line(format!(
            "Mint also gets the plugin {NAME}, with songs under open licenses, from {}. If you don't want it: mint plugins remove {ID}",
            source.shown()
        )),
        Err(error) => reporter.line(format!("{NAME} is left out: {error:#}")),
    }
}

fn write(home: &Home, state: &str) -> Result<()> {
    std::fs::create_dir_all(home.config_dir())?;
    paths::write_private(&home.starter_plugin(), state.as_bytes(), 0o600).context("cannot write config/starter-plugin")
}

/// Begins without it.
pub fn decline(home: &Home) -> Result<()> {
    if is_new(home) || wanted(home) {
        write(home, DONE)?;
    }
    Ok(())
}

pub fn wanted(home: &Home) -> bool {
    std::fs::read_to_string(home.starter_plugin()).is_ok_and(|text| text == WANTED)
}

/// Whether it still has to be fetched and Mint is ready for it.
pub fn due(ctx: &Ctx) -> bool {
    ctx.settings.features.plugins && wanted(&ctx.home) && ctx.ready(crate::services::Svc::Mintd)
}

/// Asks its source and downloads it. Takes as long as that takes, so nobody should hold the
/// operations lock meanwhile.
pub fn fetch(ctx: &Ctx, reporter: &Reporter) -> Result<Found> {
    let source = sources::built_in().and_then(|own| sources::load(&ctx.home).ok()?.into_iter().find(|source| source.key == own.key));
    let Some(source) = source.filter(|_| installs::version(&ctx.home, ID).is_none()) else {
        return Ok(None);
    };
    let key = source.key.clone();
    let answers = sources::ask(vec![source], ctx.tools.curl.clone().or_else(|| which_native("curl")).as_deref());
    let fetched = installs::find(&answers, ID, Some(&key), None)?.fetch(ctx, reporter)?;
    Ok(Some((answers.into_iter().next().context("it was asked")?, fetched)))
}

/// Puts in place what was fetched, and says how it went. For the holder of the operations lock.
pub fn finish(ctx: &Ctx, fetched: Result<Found>, reporter: &Reporter) {
    let home = &ctx.home;
    // Somebody may have decided otherwise during the download.
    if !wanted(home) {
        return;
    }
    let tried = match fetched {
        Err(error) => return reporter.line(format!("{NAME} can't be installed yet, so Mint tries again later: {error:#}")),
        Ok(None) => Ok(()),
        Ok(Some((answer, fetched))) => sources::note(home, &[answer]).and_then(|()| installs::install(ctx, fetched, reporter)).map(|()| {
            reporter.line(format!("Installed the plugin {NAME}."));
        }),
    };
    if let Err(error) = tried.and_then(|()| decline(home)) {
        // Trying a program restarts Mint for a moment, so one that doesn't work isn't tried again and again.
        let _ = decline(home);
        reporter.line(format!("{error:#}\nTo try again: mint plugins install {ID}"));
    }
}

/// Both of it, after somebody started Mint by hand.
pub fn install_now(home: &Home, reporter: &Reporter) -> Result<()> {
    let ctx = Ctx::load(home)?;
    if due(&ctx) {
        let fetched = fetch(&ctx, reporter);
        let _lock = proc::lock(&home.run_lock(), "plugin")?;
        finish(&Ctx::load(home)?, fetched, reporter);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installs::tests::{good, running, BAD};
    use crate::plugins::{self, tests::Mint};
    use crate::source_build::{build, Job};
    use crate::sources::tests::BUILT_IN;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::channel;

    /// Puts a version into the folder that passes for the built-in source, and returns its key.
    fn offer(at: &Path, version: &str, program: &[u8]) -> String {
        let dir = at.join("plugin");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let json = serde_json::json!({"id": ID, "name": NAME, "version": version, "protocol": 2, "maker": "Mint",
            "description": "Songs under open licenses.", "does": ["catalog"], "runs_for": ["plugins"], "program": ID});
        std::fs::write(dir.join("plugin.json"), json.to_string()).unwrap();
        std::fs::write(dir.join("bin").join(ID), program).unwrap();
        let job = Job { folder: &at.join("source"), plugins: &[dir], name: Some(NAME.into()), description: None, cargo: None, key: at.join("key") };
        build(&job, &Reporter::Quiet).unwrap().key
    }

    fn built_in(at: &Path, key: &str) {
        BUILT_IN.set(Some(format!("{} {key}", at.join("source").display())));
    }

    /// A Mint that can also be read from its files.
    fn new(name: &str) -> Mint {
        let mint = running(name);
        mint.0.settings.save(&mint.0.home).unwrap();
        mint
    }

    fn during(act: impl FnOnce(&Reporter)) -> String {
        let (said, lines) = channel();
        act(&Reporter::Channel(said));
        lines.iter().collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_new_mint_gets_it_once_and_never_again_by_itself() {
        let mint = new("starter");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let at: PathBuf = home.join("maker");
        let key = offer(&at, "1.0", &good("1.0"));
        built_in(&at, &key);
        assert!(!wanted(home) && !due(ctx));
        assert!(during(|reporter| begin(ctx, reporter)).contains("mint plugins remove free-music"));
        assert!(wanted(home) && during(|reporter| begin(ctx, reporter)).is_empty(), "said once");
        assert!(installs::watched(home).unwrap().is_empty(), "nothing is asked of it yet");

        // Without a connection Mint runs without it, and tries again.
        let away = at.join("away");
        std::fs::rename(at.join("source"), &away).unwrap();
        assert!(during(|reporter| install_now(home, reporter).unwrap()).contains("tries again later"));
        assert!(wanted(home));
        std::fs::rename(away, at.join("source")).unwrap();
        let said = during(|reporter| install_now(home, reporter).unwrap());
        assert!(said.contains("Installed the plugin Free music"), "{said}");
        assert!(!wanted(home) && ctx.ready(plugins::service(ID)) && ctx.wanted_plugins().contains(&plugins::service(ID)));
        assert!(std::fs::read_to_string(home.local_plugins()).unwrap().contains(r#""does":["catalog"]"#));
        assert_eq!(installs::watched(home).unwrap().len(), 1, "for its updates");

        // It only depends on plugins being on.
        let mut off = ctx.clone();
        off.settings.features.plugins = false;
        assert!(!off.wanted_plugins().contains(&plugins::service(ID)));
        off.settings.features.plugins = true;
        off.settings.features.imports = false;
        off.secrets.values.insert("CATALOG_RS_YTMUSIC_SEARCH_ENABLED".into(), "false".into());
        assert_eq!(off.wanted_plugins(), [plugins::service(ID)]);

        installs::remove(ctx, ID, &Reporter::Quiet).unwrap();
        assert!(during(|reporter| begin(ctx, reporter)).is_empty() && !due(ctx));
        install_now(home, &Reporter::Quiet).unwrap();
        assert!(installs::version(home, ID).is_none());
    }

    #[test]
    fn it_can_be_declined_and_one_that_does_not_run_is_left_alone() {
        let mint = new("starter-no");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let at: PathBuf = home.join("maker");
        let key = offer(&at, "1.0", BAD);
        built_in(&at, &key);
        let again = || std::fs::remove_file(home.starter_plugin()).unwrap();
        decline(home).unwrap();
        assert!(during(|reporter| begin(ctx, reporter)).is_empty() && !wanted(home));

        again();
        begin(ctx, &Reporter::Quiet);
        assert!(installs::remove(ctx, ID, &Reporter::Quiet).unwrap()[0].contains("not installed yet"));
        assert!(!wanted(home) && installs::remove(ctx, ID, &Reporter::Quiet).is_err());

        again();
        begin(ctx, &Reporter::Quiet);
        let said = during(|reporter| install_now(home, reporter).unwrap());
        assert!(said.contains("doesn't work here") && said.contains("mint plugins install free-music"), "{said}");
        assert!(!wanted(home) && installs::version(home, ID).is_none());

        // Without its source there is nothing to wait for.
        again();
        begin(ctx, &Reporter::Quiet);
        sources::remove(home, &key).unwrap();
        install_now(home, &Reporter::Quiet).unwrap();
        assert!(!wanted(home));
    }

    #[test]
    fn a_mint_from_before_knows_the_source_and_installs_nothing_by_itself() {
        let mint = new("starter-old");
        let (ctx, home) = (&mint.0, &mint.0.home);
        std::fs::create_dir_all(home.postgres_data()).unwrap();
        std::fs::write(home.postgres_data().join("PG_VERSION"), "18").unwrap();
        let at: PathBuf = home.join("maker");
        let key = offer(&at, "1.0", &good("1.0"));
        built_in(&at, &key);
        begin(ctx, &Reporter::Quiet);
        assert!(!wanted(home) && !home.starter_plugin().exists());

        // Nothing to add: it is listed and can be installed.
        let answers = installs::ask(ctx, &Reporter::Quiet).unwrap();
        assert!(installs::rows(ctx).unwrap().iter().any(|row| row.id == ID && row.state == "can be installed"));
        installs::install(ctx, installs::find(&answers, ID, None, None).unwrap().fetch(ctx, &Reporter::Quiet).unwrap(), &Reporter::Quiet).unwrap();
        assert!(ctx.ready(plugins::service(ID)));

        // Once removed, the source stays away too, until somebody adds it again.
        sources::remove(home, NAME).unwrap();
        assert!(sources::load(home).unwrap().is_empty());
        sources::ask_now(home).unwrap();
        assert!(sources::load(home).unwrap().is_empty());
        let address = at.join("source").display().to_string();
        sources::Offer::look(home, &address, None).unwrap().add(home).unwrap();
        assert_eq!(sources::load(home).unwrap().len(), 1);

        // Its key is known, so nobody else can sign for that address.
        let other = home.join("other");
        let wrong = offer(&other, "1.0", &good("1.0"));
        built_in(&at, &wrong);
        let refused = sources::Offer::look(home, &address, None).err().unwrap();
        assert!(format!("{refused:#}").contains("another key"), "{refused:#}");
    }

    #[test]
    fn a_restored_backup_brings_its_sources_along() {
        let mint = new("starter-move");
        let home = &mint.0.home;
        let (mine, theirs) = (home.join("mine"), home.join("theirs"));
        let key = offer(&mine, "1.0", &good("1.0"));
        built_in(&mine, &key);
        sources::ask_now(home).unwrap();
        let other = offer(&theirs, "1.0", &good("1.0"));
        let backup = serde_json::json!({"sources": [
            {"address": theirs.join("source"), "name": "Ada's plugins", "key": other, "serial": 1},
            {"address": "https://old.example.org/", "name": NAME, "key": key, "serial": 1},
        ]});
        let all = sources::with_those_of(home, backup.to_string().as_bytes()).unwrap();
        std::fs::write(home.plugin_sources(), all).unwrap();
        let sources = sources::load(home).unwrap();
        assert_eq!(sources.iter().map(|source| source.name.as_str()).collect::<Vec<_>>(), [NAME, "Ada's plugins"]);
        assert!(sources[0].shown().contains("mine"), "what is here stays as it is");
    }
}
