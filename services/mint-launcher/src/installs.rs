//! Installs plugins from a source (`sources.rs`), updates them and takes them away again.
//!
//! A plugin lives in `plugins/<id>/<version>/`, and `plugins/<id>/current` points to the version in
//! use. `config/plugins.json` says where each came from. A version whose program doesn't get ready is
//! undone and noted there, so that it is not tried again by itself. While one is being tried out,
//! `plugins/<id>/trying.json` says what was there before, for whoever comes next if it is interrupted.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::builder::now;
use crate::config::AutoUpdate;
use crate::paths::{self, Home};
use crate::plugins;
use crate::proc;
use crate::report::Reporter;
use crate::services::{self, Ctx, Svc};
use crate::starter;
use crate::sources::{self, Answer, Curl, List, Source};

use mint_sources::{feature, link, read_records};
pub use mint_sources::{Failed, Record, PROGRAM_LIMIT};

/// How long a source may be out of reach before the Health page mentions it.
const PATIENCE: u64 = 7 * 24 * 3600;

// ----- what is installed -----------------------------------------------------------------

pub fn records(home: &Home) -> Result<Vec<Record>> {
    let mut all = read_records(&home.plugin_list())?;
    // One that was installed after the backup that was restored still runs.
    for (id, plugin) in plugins::added(home) {
        if !all.iter().any(|record| record.id == id) {
            all.push(Record {
                name: plugin.map_or_else(|_| id.clone(), |plugin| plugin.name),
                version: version(home, &id).unwrap_or_default(),
                source: "?".into(),
                source_name: "unknown".into(),
                failed: None,
                id,
            });
        }
    }
    Ok(all)
}

/// Sets or, without a `record`, removes the entry of `id`.
fn note(home: &Home, id: &str, record: Option<Record>) -> Result<()> {
    let mut all = records(home)?;
    all.retain(|other| other.id != id);
    all.extend(record);
    mint_sources::write_records(&home.plugin_list(), all).context("cannot write config/plugins.json")
}

/// The sources Mint asks by itself: those somebody added, and the built-in one while there is a
/// plugin from it.
pub fn watched(home: &Home) -> Result<Vec<Source>> {
    let own = sources::built_in().map(|own| own.key);
    let records = records(home)?;
    let mut sources = sources::load(home)?;
    sources.retain(|source| Some(&source.key) != own.as_ref() || records.iter().any(|record| record.source == source.key));
    Ok(sources)
}

/// The version in use: what the link says, as that is what runs.
pub fn version(home: &Home, id: &str) -> Option<String> {
    if !plugins::plain(id) {
        return None;
    }
    let link = std::fs::read_link(home.plugins().join(id).join("current")).ok()?;
    Some(link.file_name()?.to_str()?.to_owned())
}

/// Installed plugins of a backup that are not on this computer.
pub fn missing(home: &Home, backup: &Path) -> Vec<Record> {
    let mut all = read_records(&backup.join("plugins.json")).unwrap_or_default();
    all.retain(|record| plugins::plain(&record.id) && version(home, &record.id).is_none());
    all
}

// ----- one package --------------------------------------------------------------------------

/// A version somebody can install, and the source it is from.
#[derive(Clone)]
pub struct Offer(mint_sources::Offer);

impl Deref for Offer {
    type Target = mint_sources::Offer;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Offer {
    /// What to know before agreeing.
    pub fn lines(&self, home: &Home) -> Vec<String> {
        let plugin = &self.plugin;
        let mut lines = self.about();
        if let Some(installed) = version(home, &plugin.id) {
            lines.push(format!("Replaces version {installed}."));
        } else if plugins::bundled(home).iter().any(|own| own.id == plugin.id) {
            lines.push(format!("Is used in place of the {} that came with Mint.", plugin.name));
        }
        if version(home, &plugin.id).is_none() && self.is_a_stranger(home) {
            lines.push(format!("Another maker's plugin with the id {} left data on this server. This one gets none of it and begins anew.", plugin.id));
        }
        lines.push("This is a program. It runs on this server with the rights of Mint, so it can read and change everything Mint can. Only install it if you trust its maker.".into());
        lines
    }

    /// Whether a plugin with this id and data of its own has been here before, from another source.
    fn is_a_stranger(&self, home: &Home) -> bool {
        let before = std::fs::read_to_string(home.plugin_maker(&self.plugin.id));
        before.is_ok_and(|maker| maker != self.source.key)
    }

    /// Downloads, checks and unpacks it. Others decide how long that takes, so nobody should hold the
    /// operations lock meanwhile.
    pub fn fetch(self, ctx: &Ctx, reporter: &Reporter) -> Result<Fetched> {
        let id = &self.plugin.id;
        let lock = proc::lock(&ctx.home.run().join(format!("plugin-{id}.lock")), "plugin")?;
        let staging = ctx.home.plugins().join(format!(".new-{id}"));
        let fetched = Fetched { staging, offer: self, _lock: lock };
        let (offer, files) = (&fetched.offer, fetched.files());
        let _ = std::fs::remove_dir_all(&fetched.staging);
        std::fs::create_dir_all(&files)?;
        reporter.step(format!("Fetching {} {}", offer.plugin.name, offer.version));
        let package = fetched.staging.join("package");
        offer.0.fetch(&Curl(ctx.tools.curl.as_deref()), &package, &files)?;
        plugins::read_any(&files).context("the package was refused")?;
        Ok(fetched)
    }
}

/// A version that only has to be put in place.
pub struct Fetched {
    pub offer: Offer,
    staging: PathBuf,
    _lock: proc::FileLock,
}

impl Fetched {
    fn files(&self) -> PathBuf {
        self.staging.join("files")
    }
}

impl Drop for Fetched {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.staging);
    }
}

// ----- changing what is installed --------------------------------------------------------------

/// Points `current` at a version, or at none.
fn select(home: &Home, id: &str, version: Option<&str>) -> Result<()> {
    let link = home.plugins().join(id).join("current");
    match version {
        Some(version) => paths::switch_symlink(&link, Path::new(version))?,
        None if link.is_symlink() => std::fs::remove_file(&link)?,
        None => {}
    }
    Ok(())
}

/// Runs what is selected now. While Mint is stopped it is only tried out.
fn prove(ctx: &Ctx, id: &str, reporter: &Reporter) -> Result<()> {
    let svc = plugins::service(id);
    if !ctx.is_enabled(svc) {
        return refresh(ctx, id, reporter);
    }
    let tried = ctx.refresh_plugin(id, reporter).and_then(|()| {
        // Some only fail once they begin to work.
        std::thread::sleep(Duration::from_secs(1));
        ensure!(ctx.ready(svc), "{id} stopped right after it started{}", ctx.log_excerpt(svc));
        Ok(())
    });
    if !runs(ctx) {
        ctx.stop(svc, reporter)?;
    }
    tried
}

fn runs(ctx: &Ctx) -> bool {
    services::desired_up(&ctx.home) || ctx.pid(Svc::Mintd).is_some()
}

/// Makes what runs fit what is selected. While Mint is stopped, nothing does.
fn refresh(ctx: &Ctx, id: &str, reporter: &Reporter) -> Result<()> {
    if runs(ctx) {
        return ctx.refresh_plugin(id, reporter);
    }
    ctx.stop(plugins::service(id), reporter)?;
    ctx.place_plugins(reporter)
}

/// What Mint kept for the plugin of another maker with this id: what that one had yet to hear is none of this one's
/// business.
fn forget_link(home: &Home, id: &str) -> Result<()> {
    for file in ["events", "calls"].map(|kind| home.link().join(format!("{id}.{kind}"))) {
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error).with_context(|| format!("cannot delete {}", file.display())),
            _ => {}
        }
    }
    Ok(())
}

/// Deletes all versions but the one in use and the one before.
fn tidy(home: &Home, id: &str, keep: &[&str]) {
    for entry in std::fs::read_dir(home.plugins().join(id)).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if entry.path().is_dir() && !entry.path().is_symlink() && !keep.iter().any(|keep| name == *keep) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// What has to be put back if a version doesn't work. On disk while that isn't known.
#[derive(Deserialize, Serialize)]
struct Attempt {
    version: String,
    source: String,
    before: Option<String>,
    record: Option<Record>,
    /// Where the data of another maker's feature with this id was put, and whose it is.
    #[serde(default)]
    aside: Option<(PathBuf, String)>,
}

fn attempt_file(home: &Home, id: &str) -> PathBuf {
    home.plugins().join(id).join("trying.json")
}

/// Makes everything as it was before the attempt.
fn undo(ctx: &Ctx, id: &str, attempt: Attempt, why: String, reporter: &Reporter) -> Result<()> {
    let (home, dir) = (&ctx.home, ctx.home.plugins().join(id));
    select(home, id, attempt.before.as_deref())?;
    if let Some((aside, maker)) = &attempt.aside {
        let data = home.plugin_data().join(id);
        if aside.exists() {
            let _ = std::fs::remove_dir_all(&data);
            std::fs::rename(aside, &data)?;
        }
        paths::write_private(&home.plugin_maker(id), maker.as_bytes(), 0o600)?;
    }
    let back = refresh(ctx, id, reporter);
    let _ = std::fs::remove_dir_all(dir.join(&attempt.version));
    let mut record = attempt.record;
    if let Some(record) = record.as_mut().filter(|record| record.source == attempt.source) {
        record.failed = Some(Failed { version: attempt.version, at: now(), why });
    }
    note(home, id, record)?;
    std::fs::remove_file(attempt_file(home, id))?;
    // Only if nothing else is in it.
    let _ = std::fs::remove_dir(dir);
    back
}

/// Undoes what was interrupted before its program had proved itself. The caller holds the
/// operations lock, as does whoever tries one out.
pub fn settle(ctx: &Ctx, reporter: &Reporter) {
    for entry in std::fs::read_dir(ctx.home.plugins()).into_iter().flatten().flatten() {
        let Some(id) = entry.file_name().into_string().ok().filter(|id| plugins::plain(id)) else { continue };
        let file = attempt_file(&ctx.home, &id);
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let Ok(attempt) = serde_json::from_slice::<Attempt>(&bytes) else {
            let _ = std::fs::remove_file(file);
            continue;
        };
        reporter.line(format!("Trying out {id} {} was interrupted; going back to what was there before", attempt.version));
        if let Err(error) = undo(ctx, &id, attempt, "it was interrupted while it was being tried out".into(), reporter) {
            reporter.line(format!("{id}: {error:#}"));
        }
    }
}

/// Puts a version in place. The caller holds the operations lock. If its program doesn't get ready,
/// everything is as it was before and this is an error.
pub fn install(ctx: &Ctx, fetched: Fetched, reporter: &Reporter) -> Result<()> {
    settle(ctx, reporter);
    let offer = &fetched.offer;
    let (home, id) = (&ctx.home, offer.plugin.id.as_str());
    let before = version(home, id);
    let record = records(home)?.into_iter().find(|record| record.id == id);
    ensure!(sources::load(home)?.iter().any(|source| source.key == offer.source.key), "its source was removed in the meantime");
    // The files in use must not be replaced: another maker may have the same number.
    ensure!(
        before.as_deref() != Some(offer.version.as_str()) || !matches!(plugins::added(home).get(id), Some(Ok(_))),
        "version {} of {id} is installed already; to get it anew, remove it first: mint plugins remove {id}",
        offer.version
    );
    let stranger = offer.is_a_stranger(home);
    ensure!(
        !stranger || before.is_none(),
        "{id} is installed from another source, and its data is not for this one; to change over, remove it first: mint plugins remove {id}"
    );
    let before = before.filter(|before| *before != offer.version);
    let dir = home.plugins().join(id);
    let new = Record {
        id: id.into(),
        name: offer.plugin.name.clone(),
        version: offer.version.clone(),
        source: offer.source.key.clone(),
        source_name: offer.source.name.clone(),
        // Somebody who takes an older one by hand shouldn't get that again by itself.
        failed: record.as_ref().filter(|old| old.source == offer.source.key).and_then(|old| old.failed.clone()).filter(|failed| failed.version != offer.version),
    };
    let mut attempt = Attempt { version: offer.version.clone(), source: offer.source.key.clone(), before: before.clone(), record, aside: None };
    if stranger {
        let aside = home.plugin_data().join(format!(".before-{}-{id}", now()));
        attempt.aside = Some((aside, std::fs::read_to_string(home.plugin_maker(id))?));
    }
    std::fs::create_dir_all(&dir)?;
    paths::write_private(&attempt_file(home, id), &serde_json::to_vec(&attempt)?, 0o600)
        .with_context(|| format!("cannot write to {}, so nothing was changed", dir.display()))?;
    let tried = (|| {
        let to = dir.join(&offer.version);
        if to.exists() {
            std::fs::remove_dir_all(&to)?;
        }
        std::fs::rename(fetched.files(), &to)?;
        let data = home.plugin_data().join(id);
        if let Some((aside, _)) = attempt.aside.as_ref().filter(|_| data.is_dir()) {
            std::fs::rename(&data, aside)?;
            reporter.line(format!("The data of the other {id} is in {}; delete the folder if you don't need it any more.", aside.display()));
        }
        if stranger {
            forget_link(home, id)?;
        }
        if plugins::read_any(&to)?.keeps_data() {
            std::fs::create_dir_all(home.plugin_data())?;
            paths::write_private(&home.plugin_maker(id), offer.source.key.as_bytes(), 0o600)?;
        }
        select(home, id, Some(&offer.version))?;
        prove(ctx, id, reporter)?;
        note(home, id, Some(new))?;
        Ok(std::fs::remove_file(attempt_file(home, id))?)
    })();
    if let Err(error) = tried {
        let error: anyhow::Error = error;
        let why = format!("{error:#}").lines().next().unwrap_or_default().to_string();
        let back = undo(ctx, id, attempt, why, reporter);
        let now = match (&before, offer.plugin.here().find(|(version, _)| *version != offer.version)) {
            (Some(before), _) => format!("version {before} is in use again"),
            (None, Some((other, _))) => format!("nothing was changed. Another version may work: mint plugins install {id} --version {other}"),
            (None, None) => "nothing was changed".into(),
        };
        let error = error.context(format!("{} {} doesn't work here, so {now}", offer.plugin.name, offer.version));
        return Err(match back {
            Ok(()) => error,
            Err(back) => error.context(format!("going back went wrong too ({back:#})")),
        });
    }
    tidy(home, id, &before.iter().map(String::as_str).chain([offer.version.as_str()]).collect::<Vec<_>>());
    Ok(())
}

/// A plugin that `offer` works together with and that isn't here, from the same source.
pub fn partner(home: &Home, answers: &[Answer], offer: &Offer) -> Option<Offer> {
    let missing = offer.asks.iter().filter_map(|ask| ask.strip_prefix("needs:")).find(|id| !plugins::installed(home).iter().any(|plugin| plugin.id == *id))?;
    find(answers, missing, Some(&offer.source.key), None).ok()
}

/// Why a plugin that was just installed doesn't run yet, if so.
pub fn waits(ctx: &Ctx, offer: &Offer) -> Option<String> {
    let svc = plugins::service(&offer.plugin.id);
    if ctx.release().is_none() {
        return Some("It starts together with Mint, once that is installed.".into());
    }
    if !ctx.is_enabled(svc) {
        return Some(format!("It isn't needed with the current settings, so it doesn't run yet (it is for: {}).", offer.plugin.runs_for.join(", ")));
    }
    ctx.pid(svc).is_none().then(|| "It starts together with Mint: mint start".into())
}

/// Takes an installed plugin away. Its settings and account stay. The caller holds the operations
/// lock. Returns what is left behind on purpose, for people to know.
pub fn remove(ctx: &Ctx, id: &str, reporter: &Reporter) -> Result<Vec<String>> {
    let home = &ctx.home;
    ensure!(plugins::plain(id), "no plugin {id:?} is installed; `mint plugins` lists them");
    settle(ctx, reporter);
    let was_coming = id == starter::ID && starter::wanted(home);
    if id == starter::ID {
        starter::decline(home)?;
    }
    let known = records(home)?.iter().any(|record| record.id == id);
    let own = plugins::bundled(home).into_iter().find(|plugin| plugin.id == id);
    if !known && version(home, id).is_none() {
        match own {
            _ if was_coming => return Ok(vec!["It was not installed yet, and won't be.".into()]),
            Some(own) => bail!("{} came with Mint and can't be removed on its own", own.name),
            None => bail!("no plugin {id:?} is installed; `mint plugins` lists them"),
        }
    }
    let gone = plugins::added(home).remove(id).and_then(Result::ok);
    select(home, id, None)?;
    note(home, id, None)?;
    // It is gone from here on, also if something doesn't start again.
    let after = refresh(ctx, id, reporter);
    let dir = home.plugins().join(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("{id} is out of use, but {} can't be deleted", dir.display()))?;
    }
    // It can hold names of what is in somebody's account.
    let _ = std::fs::remove_dir_all(home.plugin_cache(id));
    let _ = std::fs::remove_dir_all(crate::moved::packs(home, id));
    after.with_context(|| format!("{id} was removed, but Mint didn't start again as it should"))?;
    let mut left = Vec::new();
    if let Some(own) = own {
        left.push(format!("The {} that came with Mint is used again.", own.name));
    }
    if let Some(account) = gone.and_then(|plugin| plugin.account).map(|account| home.root.join(account.file)).filter(|file| file.is_file()) {
        left.push(format!("Its sign-in is kept in {}; delete the file if you don't need it any more.", account.display()));
    }
    let data = home.plugin_data().join(id);
    if data.is_dir() {
        left.push(format!("Its data is kept in {}; delete the folder if you don't need it any more.", data.display()));
        left.push("Its settings and passwords on this server and how it knew each member are kept in Mint as well, for when you install it again from the same source. A plugin with the same id from anybody else gets none of it.".into());
    }
    Ok(left)
}

// ----- offers and updates -------------------------------------------------------------------------

/// Asks the sources for a command, after finishing what an interrupted one left.
pub fn ask(ctx: &Ctx, reporter: &Reporter) -> Result<Vec<Answer>> {
    if let Ok(Some(_lock)) = proc::try_lock(&ctx.home.run_lock()) {
        settle(ctx, reporter);
    }
    sources::ask_now(&ctx.home)
}

/// What can be installed under this id, from one source or the only one that has it.
/// Without a `version` the newest.
pub fn find(answers: &[Answer], id: &str, from: Option<&str>, version: Option<&str>) -> Result<Offer> {
    sources::find(answers, id, from, version).map(Offer)
}

/// A newer version of an installed plugin, from its own source.
fn newer(home: &Home, record: &Record, source: &Source, list: &List) -> Option<Offer> {
    let have = version(home, &record.id)?;
    let offer = mint_sources::Offer::new(source, list, &record.id, None).ok().flatten()?;
    sources::newer(&offer.version, &have).then_some(Offer(offer))
}

/// Why a newer version has to be installed by hand: it wants what nobody has agreed to yet.
fn wants_more(home: &Home, offer: &Offer) -> Option<String> {
    let id = &offer.plugin.id;
    let has = plugins::added(home).remove(id).and_then(Result::ok);
    let new = feature::new_asks(&has.as_ref().map(|plugin| plugin.asks()).unwrap_or_default(), &offer.asks);
    let mut says = feature::sentences(&new);
    says.extend(link::more(has.as_ref().and_then(|plugin| plugin.link()), offer.link.as_ref()));
    (!new.is_empty() || !says.is_empty()).then(|| format!("{} Install it yourself: mint plugins install {id}", says.join(" ")))
}

/// Who asks for newer versions.
#[derive(Clone, Copy, PartialEq)]
pub enum By {
    /// The supervisor, which leaves out one that failed before.
    Itself,
    /// Somebody, who is told when one wants more than before.
    Hand,
    /// Somebody who has agreed to that already.
    Yes,
}

/// Newer versions that were fetched, and a line for each plugin that has none.
pub struct Updates {
    ready: Vec<Fetched>,
    lines: Vec<String>,
    well: bool,
    /// Those that stay as they are until somebody agrees to what the new version wants.
    pub waiting: Vec<String>,
}

/// Fetches newer versions, of one plugin or of all.
pub fn fetch_newer(ctx: &Ctx, answers: &[Answer], only: Option<&str>, by: By, reporter: &Reporter) -> Result<Updates> {
    let home = &ctx.home;
    let all = records(home)?;
    if let Some(id) = only.filter(|id| !all.iter().any(|record| record.id == *id)) {
        bail!("no plugin {id:?} was installed from a source");
    }
    let (mut ready, mut lines, mut well, mut waiting) = (Vec::new(), Vec::new(), true, Vec::new());
    for record in all.iter().filter(|record| only.is_none_or(|id| id == record.id)) {
        let name = &record.name;
        let Some(answer) = answers.iter().find(|answer| answer.source.key == record.source) else {
            lines.push(format!("{name}: its source ({}) is not there any more, so there are no updates.", record.source_name));
            continue;
        };
        let list = match &answer.list {
            Ok(list) => list,
            Err(error) => {
                lines.push(format!("{name}: {error:#}"));
                well = false;
                continue;
            }
        };
        let Some(offer) = newer(home, record, &answer.source, list) else {
            lines.push(format!("{name} {} is the newest.", version(home, &record.id).unwrap_or_else(|| "is not on this computer; its last version".into())));
            continue;
        };
        if by == By::Itself && record.failed.as_ref().is_some_and(|failed| failed.version == offer.version) {
            continue;
        }
        if let Some(more) = wants_more(home, &offer).filter(|_| by != By::Yes) {
            lines.push(format!("{name} {} wants more than before: {more}", offer.version));
            waiting.push(record.id.clone());
            continue;
        }
        match offer.fetch(ctx, reporter) {
            Ok(fetched) => ready.push(fetched),
            Err(error) => {
                lines.push(format!("{name}: {error:#}"));
                well = false;
            }
        }
    }
    Ok(Updates { ready, lines, well, waiting })
}

/// Puts them in place. The caller holds the operations lock. Returns what to tell, and whether all
/// went well.
pub fn apply(ctx: &Ctx, updates: Updates, reporter: &Reporter) -> (Vec<String>, bool) {
    let Updates { ready, mut lines, mut well, .. } = updates;
    for fetched in ready {
        let (id, name, version) = (fetched.offer.plugin.id.clone(), fetched.offer.plugin.name.clone(), fetched.offer.version.clone());
        // Somebody may have removed or changed it during the download.
        if !self::version(&ctx.home, &id).is_some_and(|have| sources::newer(&version, &have)) {
            continue;
        }
        match install(ctx, fetched, reporter) {
            Ok(()) => lines.push(format!("{name} was updated to {version}.")),
            Err(error) => {
                lines.push(format!("{name}: {error:#}"));
                well = false;
            }
        }
    }
    (lines, well)
}

/// Both of it, for a command.
pub fn update(ctx: &Ctx, answers: &[Answer], only: Option<&str>, by: By, reporter: &Reporter) -> Result<Updated> {
    let mut updates = fetch_newer(ctx, answers, only, by, reporter)?;
    let waiting = std::mem::take(&mut updates.waiting);
    let _lock = (!updates.ready.is_empty()).then(|| proc::lock(&ctx.home.run_lock(), "plugin")).transpose()?;
    let (lines, well) = apply(ctx, updates, reporter);
    Ok(Updated { lines, well, waiting })
}

/// How that went: a line for each plugin, whether nothing failed, and those that wait for somebody's yes.
pub struct Updated {
    pub lines: Vec<String>,
    pub well: bool,
    pub waiting: Vec<String>,
}

/// Whether the last lists have something the supervisor may install by itself.
pub fn due(home: &Home) -> bool {
    let sources = sources::load(home).unwrap_or_default();
    records(home).unwrap_or_default().iter().any(|record| {
        let Some(source) = sources.iter().find(|source| source.key == record.source) else {
            return false;
        };
        let offer = sources::last(home, source).and_then(|list| newer(home, record, source, &list));
        offer.is_some_and(|offer| record.failed.as_ref().is_none_or(|failed| failed.version != offer.version) && wants_more(home, &offer).is_none())
    })
}

// ----- telling about them --------------------------------------------------------------------------

/// A plugin, installed or offered, for lists.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub installed: Option<String>,
    /// What its source has now, if that is something else.
    pub offered: Option<String>,
    /// The source, or "Mint" for those that came with it.
    pub from: String,
    /// The key of the source; empty for those that came with Mint.
    pub key: String,
    pub state: String,
}

impl Row {
    /// For programs, in the form that the launchers of all Apothecary apps have.
    pub fn json(&self) -> serde_json::Value {
        let kind = match (&self.installed, self.key.is_empty()) {
            (_, true) => "bundled",
            (Some(_), _) => "installed",
            (None, _) => "offered",
        };
        let newer = self.installed.as_ref().and(self.offered.as_ref());
        serde_json::json!({ "id": self.id, "name": self.name, "version": self.installed.as_ref().or(self.offered.as_ref()), "kind": kind, "state": self.state, "from": self.from, "newer": newer })
    }
}

/// All of them, as far as the last lists tell. Those in use come first.
pub fn rows(ctx: &Ctx) -> Result<Vec<Row>> {
    let home = &ctx.home;
    let sources = sources::load(home)?;
    let lists: Vec<(&Source, List)> = sources.iter().filter_map(|source| Some((source, sources::last(home, source)?))).collect();
    let (records, added) = (records(home)?, plugins::added(home));
    let running = |id: &str| {
        let svc = ctx.wanted_plugins().into_iter().find(|svc| svc.name() == id);
        match svc {
            None if ctx.release().is_none() => "stopped",
            None => "not needed by the settings",
            Some(svc) if ctx.ready(svc) => "running",
            Some(_) if services::desired_up(home) => "doesn't run",
            Some(_) => "stopped",
        }
    };
    let mut rows = Vec::new();
    for record in &records {
        let have = version(home, &record.id);
        let source = sources.iter().find(|source| source.key == record.source);
        let offer = lists.iter().find(|(source, _)| source.key == record.source).and_then(|(source, list)| newer(home, record, source, list));
        let mut state: Vec<String> = match added.get(&record.id) {
            Some(Ok(_)) => vec![running(&record.id).into()],
            Some(Err(error)) => vec![format!("not used: {}", error.root_cause())],
            None => vec![format!("not on this computer; mint plugins install {}", record.id)],
        };
        if let Some(failed) = record.failed.as_ref().filter(|failed| offer.as_ref().is_some_and(|offer| offer.version == failed.version)) {
            state.push(format!("{} didn't work", failed.version));
        }
        if offer.as_ref().is_some_and(|offer| wants_more(home, offer).is_some()) {
            state.push("the new version wants more than before".into());
        }
        if source.is_none() {
            state.push("no updates, its source was removed".into());
        }
        rows.push(Row {
            id: record.id.clone(),
            name: record.name.clone(),
            installed: have,
            offered: offer.map(|offer| offer.0.version),
            from: source.map_or(&record.source_name, |source| &source.name).clone(),
            key: record.source.clone(),
            state: state.join("; "),
        });
    }
    for own in plugins::bundled(home) {
        let replaced = matches!(added.get(&own.id), Some(Ok(_)));
        rows.push(Row {
            state: if replaced { "replaced by the installed one".into() } else { running(&own.id).into() },
            installed: Some(own.version).filter(|version| !version.is_empty()),
            offered: None,
            from: "Mint".into(),
            key: String::new(),
            id: own.id,
            name: own.name,
        });
    }
    for (source, list) in &lists {
        for plugin in &list.plugins {
            if records.iter().any(|record| record.id == plugin.id && record.source == source.key) {
                continue;
            }
            rows.push(Row {
                id: plugin.id.clone(),
                name: plugin.name.clone(),
                installed: None,
                offered: plugin.newest().map(|(version, _)| version.into()),
                from: source.name.clone(),
                key: source.key.clone(),
                state: plugin.obstacle().unwrap_or_else(|| "can be installed".into()),
            });
        }
    }
    Ok(rows)
}

/// What the Health page says about plugins.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Note {
    /// `update`, `failed` or `unusable` for a plugin; `source` for a source.
    pub what: String,
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub at: Option<u64>,
    pub why: Option<String>,
}

impl Note {
    pub fn line(&self) -> String {
        let (name, version) = (&self.name, self.version.as_deref().unwrap_or_default());
        let why = self.why.as_deref().unwrap_or_default();
        match self.what.as_str() {
            "update" if !why.is_empty() => format!("Plugin {name}: version {version} is there. It wants more than before: {why}"),
            "update" => format!("Plugin {name}: version {version} is there (mint plugins update {})", self.id),
            "failed" => format!("Plugin {name}: version {version} didn't work and was undone: {why}"),
            "unusable" => format!("Plugin {name} is not used: {why}"),
            _ => format!("Plugin source {name} hasn't worked for over a week: {why}"),
        }
    }
}

pub fn notes(home: &Home, mode: AutoUpdate) -> Vec<Note> {
    let sources = sources::load(home).unwrap_or_default();
    let added = plugins::added(home);
    let mut notes = Vec::new();
    for record in records(home).unwrap_or_default() {
        let note = |what: &str| Note { what: what.into(), id: record.id.clone(), name: record.name.clone(), ..Note::default() };
        if let Some(Err(error)) = added.get(&record.id) {
            notes.push(Note { version: version(home, &record.id), why: Some(error.root_cause().to_string()), ..note("unusable") });
        }
        if mode == AutoUpdate::Off {
            continue;
        }
        let source = sources.iter().find(|source| source.key == record.source);
        let Some(offer) = source.and_then(|source| newer(home, &record, source, &sources::last(home, source)?)) else {
            continue;
        };
        match record.failed.as_ref().filter(|failed| failed.version == offer.version) {
            Some(failed) => notes.push(Note {
                version: Some(offer.0.version),
                at: Some(failed.at),
                why: Some(failed.why.clone()),
                ..note("failed")
            }),
            None => {
                let why = wants_more(home, &offer);
                if mode == AutoUpdate::Notify || why.is_some() {
                    notes.push(Note { version: Some(offer.0.version), why, ..note("update") });
                }
            }
        }
    }
    for source in watched(home).unwrap_or_default().iter().filter(|_| mode != AutoUpdate::Off) {
        if let Some(failing) = source.failing.as_ref().filter(|failing| now().saturating_sub(failing.since) > PATIENCE) {
            notes.push(Note {
                what: "source".into(),
                name: source.name.clone(),
                at: Some(failing.since),
                why: Some(failing.why.clone()),
                ..Note::default()
            });
        }
    }
    notes
}

/// What the plugins Mint can run are called, by id.
pub fn names(home: &Home) -> std::collections::BTreeMap<String, String> {
    plugins::installed(home).into_iter().map(|plugin| (plugin.id, plugin.name)).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::plugins::tests::{fake, Mint};
    use crate::source_build::{build, pack, Job};
    use crate::sources::Added;
    use mint_sources::{pick, unpack};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    const QUIET: Reporter = Reporter::Quiet;
    const NAME: &str = "ada:hunter2-secret";

    /// Somebody who makes plugins, below the folder `0`.
    pub struct Maker(PathBuf);

    impl Maker {
        pub fn new(mint: &Mint, name: &str) -> Self {
            let root = mint.0.home.join(&format!("maker-{name}"));
            std::fs::create_dir_all(root.join("demo/bin")).unwrap();
            Self(root)
        }
        pub fn folder(&self) -> PathBuf {
            self.0.join("out")
        }
        fn job<'a>(&self, folder: &'a Path, plugins: &'a [PathBuf]) -> Job<'a> {
            Job { folder, plugins, name: Some("Ada's plugins".into()), description: None, cargo: None, key: self.0.join("key") }
        }
        pub fn offer(&self, version: &str, program: &[u8]) -> Result<List> {
            self.offer_as(version, 2, program)
        }
        /// One that is a feature as well.
        fn offer_feature(&self, version: &str, feature: serde_json::Value) -> Result<List> {
            self.offer_with(version, 2, serde_json::json!({"does": ["music", "feature"], "runs_for": ["plugins"], "feature": feature}), &good(version))
        }
        fn offer_as(&self, version: &str, protocol: u32, program: &[u8]) -> Result<List> {
            self.offer_with(version, protocol, serde_json::json!({}), program)
        }
        fn offer_with(&self, version: &str, protocol: u32, more: serde_json::Value, program: &[u8]) -> Result<List> {
            let dir = self.0.join("demo");
            let mut json = serde_json::json!({"id": "demo", "name": "Ada's Demo", "version": version, "protocol": protocol, "maker": "Ada",
                "description": "Shows how it works.", "does": ["music"], "runs_for": ["imports"], "program": "demo-program",
                "account": {"label": "Demo account", "file": "config/demo-account"}});
            json.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            std::fs::write(dir.join("plugin.json"), json.to_string()).unwrap();
            std::fs::write(dir.join("bin/demo-program"), program).unwrap();
            build(&self.job(&self.folder(), &[dir]), &QUIET)
        }
        fn rewrite(&self, change: impl Fn(&mut serde_json::Value)) {
            let file = self.folder().join(sources::LIST);
            let mut list: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            change(&mut list);
            std::fs::write(file, list.to_string()).unwrap();
        }
    }

    pub fn good(version: &str) -> Vec<u8> {
        // What follows an ELF file is ignored.
        [std::fs::read(fake()).unwrap(), version.into()].concat()
    }
    pub const BAD: &[u8] = b"#!/bin/sh\necho the cable is missing\nexit 1\n";

    /// A plain web server for a folder that wants a name and password and has a secret path. It also
    /// looks at what every program on this computer was started with while somebody asks.
    fn serve(folder: PathBuf) -> (String, Arc<Mutex<Vec<String>>>) {
        use base64::Engine;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let known = format!("authorization: basic {}", base64::engine::general_purpose::STANDARD.encode(NAME)).to_lowercase();
        let answer = move |stream: TcpStream| -> std::io::Result<()> {
            let lines: Vec<String> = BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty()).collect();
            for entry in std::fs::read_dir("/proc")?.flatten() {
                let args = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
                let args = String::from_utf8_lossy(&args).replace('\0', " ");
                if args.contains("hunter2-secret") || args.contains("s3cret-path") {
                    log.lock().unwrap().push(format!("LEAK {args}"));
                }
            }
            let path = lines[0].split(' ').nth(1).unwrap_or_default().to_owned();
            log.lock().unwrap().push(path.clone());
            let allowed = lines.iter().any(|line| line.to_lowercase() == known);
            let body = path.strip_prefix("/s3cret-path/").and_then(|file| std::fs::read(folder.join(file)).ok());
            let (status, body) = match body {
                _ if !allowed => ("401 Unauthorized", Vec::new()),
                Some(body) => ("200 OK", body),
                None => ("404 Not Found", Vec::new()),
            };
            let mut stream = stream;
            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
            stream.write_all(&body)
        };
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = answer(stream);
            }
        });
        (format!("http://{NAME}@127.0.0.1:{port}/s3cret-path/"), seen)
    }

    fn curl() -> Option<PathBuf> {
        crate::deps::which_native("curl")
    }
    fn add(home: &Home, address: &str) -> Result<Added> {
        sources::Offer::look(home, address, curl().as_deref())?.add(home)
    }
    fn get(ctx: &Ctx, reporter: &Reporter) -> Result<()> {
        get_version(ctx, None, reporter)
    }
    fn get_version(ctx: &Ctx, version: Option<&str>, reporter: &Reporter) -> Result<()> {
        install(ctx, find(&sources::ask_now(&ctx.home)?, "demo", None, version)?.fetch(ctx, reporter)?, reporter)
    }
    /// As the supervisor does it.
    fn update(ctx: &Ctx, answers: &[Answer], only: Option<&str>, by_hand: bool, reporter: &Reporter) -> Result<(Vec<String>, bool)> {
        Ok(apply(ctx, fetch_newer(ctx, answers, only, if by_hand { By::Hand } else { By::Itself }, reporter)?, reporter))
    }
    fn exe(ctx: &Ctx) -> String {
        proc::proc_info(ctx.pid(plugins::service("demo")).unwrap()).exe.unwrap().display().to_string()
    }
    fn text<T>(result: Result<T>) -> String {
        format!("{:#}", result.err().expect("it must fail"))
    }

    /// Mint with everything pretended, so that installing really restarts it.
    pub fn running(name: &str) -> Mint {
        let mut mint = Mint::new(name);
        mint.0.tools.curl = curl();
        let free = || plugins::free_port(&mint.0.settings.ports.all()).unwrap();
        let (api, realtime, catalog) = (free(), free(), free());
        (mint.0.settings.ports.api, mint.0.settings.ports.realtime, mint.0.settings.ports.catalog) = (api, realtime, catalog);
        let release = mint.0.home.releases().join("one");
        std::fs::create_dir_all(release.join("bin")).unwrap();
        std::fs::copy(fake(), release.join("bin/mintd")).unwrap();
        services::set_desired(&mint.0.home, true).unwrap();
        mint.0.start(plugins::service("demo"), &QUIET).unwrap();
        mint.0.start(Svc::Mintd, &QUIET).unwrap();
        mint
    }

    #[test]
    fn a_plugin_comes_from_a_web_server_and_stays_up_to_date() {
        let mint = running("web");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let (said, lines) = std::sync::mpsc::channel();
        let reporter = Reporter::Channel(said);
        let maker = Maker::new(&mint, "ada");
        let (address, seen) = serve(maker.folder());
        assert!(text(add(home, &address)).contains("404"), "nothing is there yet");
        maker.offer("1.0", &good("1.0")).unwrap();
        assert!(text(add(home, &address.replace("hunter2", "hunter3"))).contains("refused (401)"));
        assert_eq!((add(home, &address).unwrap(), add(home, &address).unwrap()), (Added::New, Added::Known));
        assert_eq!(std::fs::metadata(home.plugin_sources()).unwrap().permissions().mode() & 0o777, 0o600);

        // It replaces the one of the release, and mintd hears of it.
        let mintd = || ctx.pid(Svc::Mintd).unwrap();
        let first = mintd();
        assert!(exe(ctx).contains("releases/one/"));
        get(ctx, &reporter).unwrap();
        assert!(exe(ctx).ends_with("plugins/demo/1.0/bin/demo-program") && ctx.ready(plugins::service("demo")));
        assert_ne!(mintd(), first, "it has another name now");
        assert_eq!(ctx.wanted_plugins().len(), 1, "never two with one id");
        assert_eq!(plugins::installed(home)[0].name, "Ada's Demo");
        assert!(text(get(ctx, &reporter)).contains("installed already"));

        // An update. Only the plugin starts again.
        let before = mintd();
        maker.offer("1.1", &good("1.1")).unwrap();
        assert!(!due(home), "nobody has asked yet");
        assert!(notes(home, AutoUpdate::Notify).is_empty());
        let answers = sources::ask_now(home).unwrap();
        assert!(due(home));
        let told = notes(home, AutoUpdate::Notify);
        assert_eq!((told[0].what.as_str(), told[0].version.as_deref()), ("update", Some("1.1")));
        assert!(notes(home, AutoUpdate::Off).is_empty());
        let (said, well) = update(ctx, &answers, None, false, &reporter).unwrap();
        assert!(well && said[0].contains("updated to 1.1"), "{said:?}");
        assert!(exe(ctx).contains("/1.1/") && mintd() == before && !due(home));
        assert!(home.plugins().join("demo/1.0").is_dir(), "the one before is kept");

        // One that doesn't work is undone, and tried again only by hand.
        maker.offer("1.2", BAD).unwrap();
        let answers = sources::ask_now(home).unwrap();
        let (said, well) = update(ctx, &answers, None, false, &reporter).unwrap();
        assert!(!well && said[0].contains("version 1.1 is in use again") && said[0].contains("the cable is missing"), "{said:?}");
        assert!(exe(ctx).contains("/1.1/") && ctx.ready(plugins::service("demo")) && ctx.ready(Svc::Mintd));
        assert!(!home.plugins().join("demo/1.2").exists() && home.plugins().join("demo/1.0").exists());
        assert!(!due(home) && update(ctx, &answers, None, false, &reporter).unwrap().0.is_empty());
        assert_eq!(notes(home, AutoUpdate::Apply)[0].what, "failed");
        assert!(!update(ctx, &answers, Some("demo"), true, &reporter).unwrap().1);
        assert!(text(update(ctx, &answers, Some("other"), true, &reporter)).contains("no plugin"));
        maker.offer("1.3", &good("1.3")).unwrap();
        assert!(update(ctx, &sources::ask_now(home).unwrap(), None, false, &reporter).unwrap().1);
        assert!(exe(ctx).contains("/1.3/") && notes(home, AutoUpdate::Apply).is_empty());

        // The release changes underneath: the installed one stays.
        mint.release("two", true);
        assert!(plugins::installed(home)[0].name == "Ada's Demo" && exe(ctx).contains("/1.3/"));

        std::fs::write(home.join("config/demo-account"), "new").unwrap();
        mint.release("one", true);
        let left = remove(ctx, "demo", &reporter).unwrap();
        assert!(left[0].contains("came with Mint") && left[1].contains("demo-account"), "{left:?}");
        assert!(exe(ctx).contains("releases/one/") && !home.plugins().join("demo").exists() && home.join("config/demo-account").exists());
        assert!(text(remove(ctx, "demo", &reporter)).contains("came with Mint"));

        // Without one in the release there is none afterwards, and mintd knows.
        mint.release("none", false);
        std::fs::create_dir_all(home.releases().join("none/bin")).unwrap();
        std::fs::copy(fake(), home.releases().join("none/bin/mintd")).unwrap();
        get(ctx, &reporter).unwrap();
        let before = mintd();
        remove(ctx, "demo", &reporter).unwrap();
        assert!(mintd() != before && ctx.ready(Svc::Mintd) && ctx.pid(plugins::service("demo")).is_none());
        assert_eq!(std::fs::read_to_string(home.local_plugins()).unwrap(), "[]");
        assert!(text(remove(ctx, "demo", &reporter)).contains("no plugin"));

        // The address is in one file and nowhere else.
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|line| line.ends_with(".mintplugin")) && !seen.iter().any(|line| line.starts_with("LEAK")), "{seen:?}");
        drop(reporter);
        let said: String = lines.iter().collect();
        let secret = |text: &str| ["hunter2", "s3cret", "ada:"].iter().any(|part| text.contains(part));
        assert!(said.contains("Fetching") && !secret(&said), "{said}");
        let source = &sources::load(home).unwrap()[0];
        assert!(!secret(&source.shown()));
        let found = proc::capture(std::process::Command::new("grep").args(["-rlE", "hunter2|s3cret"]).arg(&home.root)).unwrap();
        assert_eq!(found, home.plugin_sources().display().to_string());
    }

    #[test]
    fn nothing_but_what_the_maker_signed_is_used() {
        let mut mint = Mint::new("trust");
        mint.0.tools.curl = curl();
        let (ctx, home) = (&mint.0, &mint.0.home);
        let (maker, other) = (Maker::new(&mint, "ada"), Maker::new(&mint, "eve"));
        let folder = maker.folder().display().to_string();
        maker.offer("1.0", &good("1.0")).unwrap();
        add(home, &folder).unwrap();
        let (list, signature) = (maker.folder().join(sources::LIST), maker.folder().join(sources::SIGNATURE));
        let old = (std::fs::read(&list).unwrap(), std::fs::read(&signature).unwrap());
        // Mint is stopped: the program is only tried out.
        get(ctx, &QUIET).unwrap();
        assert!(ctx.pid(plugins::service("demo")).is_none());
        assert_eq!(version(home, "demo").as_deref(), Some("1.0"));
        let failing = |words: &str| {
            let error = text(sources::ask_now(home).unwrap().remove(0).list);
            assert!(error.contains(words), "{error}");
            assert!(sources::load(home).unwrap()[0].failing.is_some() && sources::last(home, &sources::load(home).unwrap()[0]).is_some());
            let (said, well) = update(ctx, &sources::ask_now(home).unwrap(), None, true, &QUIET).unwrap();
            assert!(!well && said[0].contains(words) && version(home, "demo").as_deref() == Some("1.0"), "{said:?}");
        };

        maker.offer("1.1", &good("1.1")).unwrap();
        let new = (std::fs::read(&list).unwrap(), std::fs::read(&signature).unwrap());
        sources::ask_now(home).unwrap();
        // An old list, shown again.
        std::fs::write(&list, &old.0).unwrap();
        std::fs::write(&signature, &old.1).unwrap();
        failing("older than one that was there before");
        // A changed one, without and with a signature of somebody else.
        std::fs::write(&list, &new.0).unwrap();
        std::fs::write(&signature, &new.1).unwrap();
        maker.rewrite(|list| list["serial"] = (u64::MAX / 2).into());
        failing("was changed, or is being uploaded");
        assert!(text(maker.offer("1.2", &good("1.2"))).contains("not written by the last build"), "nor is it signed for its maker");
        std::fs::remove_file(&signature).unwrap();
        failing("signature of its list is missing");
        other.offer("9.0", &good("9.0")).unwrap();
        for name in [sources::LIST, sources::SIGNATURE] {
            std::fs::copy(other.folder().join(name), maker.folder().join(name)).unwrap();
        }
        failing("signed with another key");
        assert!(text(add(home, &folder)).contains("with another key"));
        assert!(text(maker.offer("1.2", &good("1.2"))).contains("signed with another key"), "its maker notices too");
        // Out of reach is nothing to worry about for a week.
        std::fs::remove_file(&list).unwrap();
        failing("can't be read");
        assert!(notes(home, AutoUpdate::Notify).iter().all(|note| note.what != "source"));
        let file = std::fs::read_to_string(home.plugin_sources()).unwrap();
        let since = sources::load(home).unwrap()[0].failing.clone().unwrap().since;
        std::fs::write(home.plugin_sources(), file.replace(&since.to_string(), &(since - PATIENCE - 60).to_string())).unwrap();
        assert!(notes(home, AutoUpdate::Notify).iter().any(|note| note.what == "source" && note.line().contains("over a week")));
        assert!(notes(home, AutoUpdate::Off).is_empty());

        // The right list, but another package.
        std::fs::write(&list, &new.0).unwrap();
        std::fs::write(&signature, &new.1).unwrap();
        let package = maker.folder().join("demo").join(format!("demo-1.1-{}.mintplugin", sources::platform()));
        let right = std::fs::read(&package).unwrap();
        for wrong in [[&right[..right.len() - 1], b"x"].concat(), right[1..].to_vec(), [&right[..], b"x"].concat()] {
            std::fs::write(&package, wrong).unwrap();
            let (said, well) = update(ctx, &sources::ask_now(home).unwrap(), None, true, &QUIET).unwrap();
            assert!(!well && (said[0].contains("not the one its maker signed") || said[0].contains("larger than it may be")), "{said:?}");
            assert!(!home.plugins().join("demo/1.1").exists() && !home.plugins().join(".new-demo").exists());
        }
        assert!(sources::load(home).unwrap()[0].failing.is_none(), "the source itself works again");
        std::fs::write(&package, right).unwrap();
        assert!(update(ctx, &sources::ask_now(home).unwrap(), None, true, &QUIET).unwrap().1);
        assert_eq!(version(home, "demo").as_deref(), Some("1.1"));
    }

    #[test]
    fn a_folder_is_a_source_too() {
        let mint = Mint::new("folder");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        let folder = maker.folder().display().to_string();
        let first = maker.offer("1.0", &good("1.0")).unwrap();
        assert_eq!(std::fs::metadata(maker.0.join("key")).unwrap().permissions().mode() & 0o777, 0o600);
        let again = maker.offer("1.0", &good("1.0")).unwrap();
        assert!(again.serial > first.serial && again.plugins == first.plugins, "the same files, the same package");
        assert!(text(maker.offer("1.0", b"else")).contains("raise \"version\""));
        assert!(text(maker.offer("1.0-beta", b"else")).contains("\"version\""));
        for version in ["1.1", "1.10", "1.9"] {
            maker.offer(version, &good(version)).unwrap();
        }
        let list = maker.offer("1.9", &good("1.9")).unwrap();
        let versions: Vec<&str> = list.plugins[0].versions.iter().map(|version| version.version.as_str()).collect();
        assert_eq!(versions, ["1.10", "1.9", "1.1"]);
        assert_eq!(std::fs::read_dir(maker.folder().join("demo")).unwrap().count(), 3);
        // Without its key the folder can't go on, and no new one is made in silence.
        std::fs::rename(maker.0.join("key"), maker.0.join("away")).unwrap();
        assert!(text(maker.offer("2.0", &good("2.0"))).contains("Put your copy of it back") && !maker.0.join("key").exists());
        std::fs::rename(maker.0.join("away"), maker.0.join("key")).unwrap();

        add(home, &folder).unwrap();
        // Its newest version needs another Mint, so the release's own stays in use.
        get(ctx, &QUIET).unwrap();
        assert_eq!(version(home, "demo").as_deref(), Some("1.10"));
        assert_eq!(plugins::installed(home)[0].name, "Ada's Demo");
        let file = home.plugins().join("demo/1.10/plugin.json");
        let json = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, json.replace("\"protocol\":2", "\"protocol\":3")).unwrap();
        assert_eq!(plugins::installed(home)[0].name, "Demo");
        assert!(plugins::unusable(home)[0].contains("it needs protocol 3, this Mint speaks 2"));
        assert_eq!(notes(home, AutoUpdate::Off)[0].what, "unusable");
        ctx.start(plugins::service("demo"), &QUIET).unwrap();
        assert!(exe(ctx).contains("releases/one/"));
        get(ctx, &QUIET).unwrap();
        assert!(plugins::unusable(home).is_empty(), "damaged files can be fetched again");

        // Two that offer the same.
        let other = Maker::new(&mint, "eve");
        other.offer("9.0", &good("9.0")).unwrap();
        add(home, &other.folder().display().to_string()).unwrap();
        let answers = sources::ask_now(home).unwrap();
        assert!(text(find(&answers, "demo", None, None)).contains("more than one source"));
        assert!(text(find(&answers, "demo", Some("Ada's plugins"), None)).contains("use its number"));
        assert_eq!(find(&answers, "demo", Some("2"), None).unwrap().version, "9.0");
        assert!(text(find(&answers, "else", None, None)).contains("no source offers"));
        assert!(update(ctx, &answers, None, true, &QUIET).unwrap().0[0].contains("is the newest"), "only from its own source");
        assert!(update(ctx, &answers, None, true, &QUIET).unwrap().1);
        assert_eq!(rows(ctx).unwrap().len(), 3);

        // A backup brings the source and the name of the plugin to another computer.
        let backup = home.join("backup");
        std::fs::create_dir(&backup).unwrap();
        std::fs::copy(home.plugin_list(), backup.join("plugins.json")).unwrap();
        assert!(missing(home, &backup).is_empty());
        sources::remove(home, "1").unwrap();
        assert!(update(ctx, &sources::ask_now(home).unwrap(), None, true, &QUIET).unwrap().0[0].contains("is not there any more"));
        remove(ctx, "demo", &QUIET).unwrap();
        assert_eq!(missing(home, &backup)[0].version, "1.10");
    }

    #[test]
    fn one_computer_can_build_for_both_kinds() {
        let mint = Mint::new("kinds");
        let maker = Maker::new(&mint, "ada");
        let dir = maker.0.join("demo");
        let mut arm = good("1.0");
        arm[18] = 183;
        let ready = |platform: &str, program: &[u8]| {
            std::fs::create_dir_all(dir.join("bin").join(platform)).unwrap();
            std::fs::write(dir.join("bin").join(platform).join("demo-program"), program).unwrap();
        };
        let platforms = |list: &List| list.plugins[0].versions[0].packages.keys().cloned().collect::<Vec<_>>();
        // The other kind ready beside the one in bin/, then both, then in two runs.
        let (own, other) = (sources::platform(), if cfg!(target_arch = "x86_64") { "linux-aarch64" } else { "linux-x86_64" });
        let foreign = if cfg!(target_arch = "x86_64") { arm } else { [&good("1.0")[..18], &[62], &good("1.0")[19..]].concat() };
        ready(other, &foreign);
        assert_eq!(platforms(&maker.offer("1.0", &good("1.0")).unwrap()), ["linux-aarch64", "linux-x86_64"]);
        ready(&own, b"#!/bin/sh\n");
        maker.offer("1.1", &good("1.1")).unwrap();
        let package = maker.folder().join(format!("demo/demo-1.1-{own}.mintplugin"));
        assert!(std::fs::metadata(package).unwrap().len() < 2000, "the ready one counts");
        std::fs::remove_dir_all(dir.join("bin").join(other)).unwrap();
        assert_eq!(platforms(&maker.offer("1.2", b"").unwrap()), std::slice::from_ref(&own));
        std::fs::remove_dir_all(dir.join("bin").join(&own)).unwrap();
        ready(other, &foreign);
        std::fs::remove_file(dir.join("bin/demo-program")).unwrap();
        let job = [dir.clone()];
        assert_eq!(platforms(&build(&maker.job(&maker.folder(), &job), &QUIET).unwrap()), ["linux-aarch64", "linux-x86_64"]);

        ready(other, &good("1.3"));
        assert!(text(maker.offer("1.3", &good("1.3"))).contains("was made for"));
        ready("amiga-m68k", b"");
        assert!(text(maker.offer("1.4", &good("1.4"))).contains("no kind of computer"));
    }

    #[test]
    fn only_plugins_can_be_removed() {
        let mint = Mint::new("names");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        maker.offer("1.0", &good("1.0")).unwrap();
        add(home, &maker.folder().display().to_string()).unwrap();
        get(ctx, &QUIET).unwrap();
        for id in ["..", ".", "", "demo/", "demo/..", &home.root.display().to_string()] {
            assert!(text(remove(ctx, id, &QUIET)).contains("no plugin"), "{id}");
            assert_eq!(version(home, id), None);
        }
        assert!(home.current().is_symlink() && plugins::added(home)["demo"].is_ok());

        // Installed after the backup that was put back: it still runs, so it is still listed.
        std::fs::remove_file(home.plugin_list()).unwrap();
        assert_eq!((rows(ctx).unwrap()[0].id.as_str(), rows(ctx).unwrap()[0].installed.as_deref()), ("demo", Some("1.0")));
        assert!(update(ctx, &[], Some("demo"), true, &QUIET).unwrap().0[0].contains("no updates"));
        remove(ctx, "demo", &QUIET).unwrap();
        assert!(records(home).unwrap().is_empty());
    }

    #[test]
    fn a_plugin_that_brings_music_over_says_which_links_and_accounts() {
        let mint = running("brings");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        let brings = serde_json::json!({"does": ["import", "feature"], "runs_for": ["plugins", "imports"], "feature": {"contract": 1},
            "import": {"hosts": ["open.example.com"], "account": {"host": "accounts.example.com"}}});
        let list = maker.offer_with("1.0", 2, brings, &good("1.0")).unwrap();
        assert_eq!(list.plugins[0].versions[0].asks, ["data", "links:open.example.com", "signs-in:accounts.example.com"]);
        add(home, &maker.folder().display().to_string()).unwrap();
        let lines = find(&sources::ask_now(home).unwrap(), "demo", None, None).unwrap().lines(home);
        assert!(lines.iter().any(|line| line.contains("sign in at accounts.example.com")), "{lines:?}");
        get(ctx, &QUIET).unwrap();
        assert_eq!(version(home, "demo").as_deref(), Some("1.0"), "what is installed is what was said");
    }

    #[test]
    fn a_feature_asks_before_it_gets_more_and_leaves_its_data() {
        let mint = running("wants");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        let page = serde_json::json!({"contract": 1, "pages": [{"id": "garden", "name": "Garden"}]});
        let hears = serde_json::json!({"contract": 1, "pages": [{"id": "garden", "name": "Garden"}], "hears": ["played"]});
        let offered = || find(&sources::ask_now(home).unwrap(), "demo", None, None).unwrap();

        // Its maker hears of a mistake, and the signed list says what it wants.
        let error = text(maker.offer_feature("1.0", serde_json::json!({"contract": 1, "hears": ["everything"]})));
        assert!(error.contains("plugin.json can't be used") && error.contains("doesn't know \"everything\""), "{error}");
        assert!(text(maker.offer_with("1.0", 2, serde_json::json!({"feature": {"contract": 1}}), &good("1.0"))).contains("doesn't name it"));
        let list = maker.offer_feature("1.0", page.clone()).unwrap();
        assert_eq!(list.plugins[0].versions[0].asks, ["data", "shows:page"]);
        add(home, &maker.folder().display().to_string()).unwrap();
        let lines = offered().lines(home);
        assert!(lines.contains(&"Adds pages.".to_string()) && lines.contains(&"Keeps its own data on this server.".to_string()), "{lines:?}");
        get(ctx, &QUIET).unwrap();
        let data = home.plugin_data().join("demo");
        std::fs::write(data.join("ada.json"), "a garden").unwrap();
        let known = std::fs::read_to_string(home.local_plugins()).unwrap();
        assert!(known.contains("/plugins/demo/current/plugin.json"), "{known}");

        // An update that wants nothing new comes by itself, and mintd runs on.
        let mintd = ctx.pid(Svc::Mintd).unwrap();
        maker.offer_feature("1.1", page).unwrap();
        sources::ask_now(home).unwrap();
        assert!(due(home));
        assert!(update(ctx, &sources::ask_now(home).unwrap(), None, false, &QUIET).unwrap().1);
        assert_eq!((version(home, "demo").as_deref(), ctx.pid(Svc::Mintd)), (Some("1.1"), Some(mintd)));
        assert_eq!(std::fs::read_to_string(home.local_plugins()).unwrap(), known);

        // One that wants more waits for somebody who reads that.
        maker.offer_feature("1.2", hears.clone()).unwrap();
        let answers = sources::ask_now(home).unwrap();
        assert!(!due(home), "Mint doesn't try it again and again");
        let (said, well) = update(ctx, &answers, None, false, &QUIET).unwrap();
        assert!(well && version(home, "demo").as_deref() == Some("1.1"));
        assert_eq!(said, ["Ada's Demo 1.2 wants more than before: Learns which songs members play. Never during a private session. Install it yourself: mint plugins install demo"]);
        assert!(notes(home, AutoUpdate::Apply)[0].line().contains("It wants more than before: Learns"));
        assert!(rows(ctx).unwrap()[0].state.contains("wants more than before"));
        get(ctx, &QUIET).unwrap();
        assert_eq!(version(home, "demo").as_deref(), Some("1.2"));
        assert!(notes(home, AutoUpdate::Apply).is_empty());

        // A package that wants more than its list says, as from a Mint that didn't know features.
        maker.offer_feature("1.3", hears).unwrap();
        let file = maker.folder().join(sources::LIST);
        let mut list: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        list["plugins"][0]["versions"][0]["asks"] = serde_json::json!(["data", "shows:page"]);
        let key: [u8; 32] = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, std::fs::read_to_string(maker.0.join("key")).unwrap().trim()).unwrap().try_into().unwrap();
        let signature = ed25519_dalek::Signer::sign(&ed25519_dalek::SigningKey::from_bytes(&key), list.to_string().as_bytes());
        std::fs::write(&file, list.to_string()).unwrap();
        std::fs::write(maker.folder().join(sources::SIGNATURE), base64::Engine::encode(&base64::engine::general_purpose::STANDARD, signature.to_bytes())).unwrap();
        let error = text(get(ctx, &QUIET));
        assert!(error.contains("asks for more than its source says"), "{error}");
        assert_eq!(version(home, "demo").as_deref(), Some("1.2"));

        let left = remove(ctx, "demo", &QUIET).unwrap();
        assert!(["Its data is kept in", "settings and passwords"].iter().all(|part| left.iter().any(|line| line.contains(part))), "{left:?}");
        assert_eq!(std::fs::read(data.join("ada.json")).unwrap(), b"a garden");
        assert!(!home.plugin_cache("demo").exists());

        // From the same source it finds everything again; from another it can't take its place, and gets nothing.
        maker.offer_feature("1.4", serde_json::json!({"contract": 1, "pages": [{"id": "garden", "name": "Garden"}]})).unwrap();
        get(ctx, &QUIET).unwrap();
        assert!(std::fs::read_to_string(home.local_plugins()).unwrap().contains("\"maker\""));
        let eve = Maker::new(&mint, "eve");
        let key = eve.offer_feature("2.0", serde_json::json!({"contract": 1, "pages": [{"id": "garden", "name": "Garden"}]})).unwrap().key;
        add(home, &eve.folder().display().to_string()).unwrap();
        let hers = || find(&sources::ask_now(home).unwrap(), "demo", Some(&key), None).unwrap();
        let take = || install(ctx, hers().fetch(ctx, &QUIET).unwrap(), &QUIET);
        assert!(text(take()).contains("remove it first"));
        remove(ctx, "demo", &QUIET).unwrap();
        assert!(hers().lines(home).iter().any(|line| line.contains("Another maker's plugin")));
        // One that doesn't run leaves everything as it was.
        eve.offer_with("2.1", 2, serde_json::json!({"does": ["feature"], "runs_for": ["plugins"], "feature": {"contract": 1, "pages": [{"id": "garden", "name": "Garden"}]}}), BAD).unwrap();
        assert!(take().is_err());
        assert_eq!(std::fs::read(data.join("ada.json")).unwrap(), b"a garden");
        eve.offer_feature("2.2", serde_json::json!({"contract": 1, "pages": [{"id": "garden", "name": "Garden"}]})).unwrap();
        take().unwrap();
        assert!(data.is_dir() && !data.join("ada.json").exists());
        let aside = std::fs::read_dir(home.plugin_data()).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.display().to_string().contains(".before-"));
        assert_eq!(std::fs::read(aside.unwrap().join("ada.json")).unwrap(), b"a garden");
    }

    #[test]
    fn what_a_plugin_hears_and_does_is_agreed_to_and_told_to_mintd() {
        let mint = running("links");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        let offer = |maker: &Maker, version: &str, hears: &[&str], acts: &[&str]| {
            let link = serde_json::json!({"version": 1, "hears": hears, "acts": acts});
            maker.offer_with(version, 2, serde_json::json!({"does": ["link"], "runs_for": ["plugins"], "account": null, "link": link}), &good(version))
        };
        // Its maker hears of a mistake; what it wants is in the signed list and in the words people read.
        let bare = serde_json::json!({"does": ["link"], "runs_for": ["plugins"], "account": null});
        assert!(text(maker.offer_with("1.0", 2, bare, &good("1.0"))).contains("there is no \"link\" that says"));
        assert!(text(offer(&maker, "1.0", &["Songs!"], &[])).contains("no name of an event or act"));
        let list = offer(&maker, "1.0", &["song.liked"], &["player.pause"]).unwrap();
        assert_eq!(list.plugins[0].versions[0].asks, ["data", "link"]);
        assert_eq!(list.plugins[0].versions[0].link.as_ref().unwrap().acts, ["player.pause"]);
        add(home, &maker.folder().display().to_string()).unwrap();
        let lines = find(&sources::ask_now(home).unwrap(), "demo", None, None).unwrap().lines(home);
        for said in ["Hears when: somebody liked a song.", "Can: pause the music, also in the name of members", "Keeps its own data on this server."] {
            assert!(lines.iter().any(|line| line.contains(said)), "{said} is not in {lines:?}");
        }
        get(ctx, &QUIET).unwrap();
        let entry = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(home.local_plugins()).unwrap()).unwrap()[0].take();
        assert_eq!(entry()["link"], serde_json::json!({"version": 1, "hears": ["song.liked"], "acts": ["player.pause"]}));
        // Where Mint reads what the plugin says about itself. The folders are a matter between it and the launcher.
        assert!(entry()["manifest"].as_str().unwrap().ends_with("/plugins/demo/current/plugin.json") && entry().get("host").is_none(), "{}", entry());
        assert!(entry().get("data").is_none() && home.plugin_data().join("demo").is_dir());
        let of_program = ctx.plugin_command("demo").unwrap();
        let env: Vec<_> = of_program.get_envs().filter_map(|(key, _)| key.to_str()).collect();
        assert!(["MINT_PLUGIN_DATA", "MINT_PLUGIN_CACHE"].iter().all(|key| env.contains(key)) && !env.contains(&"MINT_PLUGIN_HOST"), "{env:?}");

        // The same or less comes by itself.
        offer(&maker, "1.1", &[], &["player.pause"]).unwrap();
        assert!(update(ctx, &sources::ask_now(home).unwrap(), None, false, &QUIET).unwrap().1);
        assert_eq!((version(home, "demo").as_deref(), &entry()["link"]["hears"]), (Some("1.1"), &serde_json::json!([])));
        // More doesn't, until somebody agrees.
        offer(&maker, "1.2", &["song.*"], &["player.pause"]).unwrap();
        let answers = sources::ask_now(home).unwrap();
        assert!(!due(home));
        let waiting = super::update(ctx, &answers, None, By::Hand, &QUIET).unwrap();
        assert!(waiting.well && waiting.waiting == ["demo"] && version(home, "demo").as_deref() == Some("1.1"));
        assert!(waiting.lines[0].contains("wants more than before: Hears when: somebody listened to a song, somebody liked a song."), "{:?}", waiting.lines);
        assert!(!waiting.lines[0].contains("pause the music"), "only what is new");
        let taken = super::update(ctx, &answers, Some("demo"), By::Yes, &QUIET).unwrap();
        assert!(taken.well && taken.waiting.is_empty() && version(home, "demo").as_deref() == Some("1.2"), "{:?}", taken.lines);

        // What it had yet to hear waits for the same maker's plugin, and for nobody else's.
        std::fs::create_dir_all(home.link()).unwrap();
        let files = ["demo.events", "demo.calls", "other.events"].map(|name| home.link().join(name));
        files.iter().for_each(|file| std::fs::write(file, "kept").unwrap());
        remove(ctx, "demo", &QUIET).unwrap();
        get(ctx, &QUIET).unwrap();
        assert!(files.iter().all(|file| file.exists()));
        remove(ctx, "demo", &QUIET).unwrap();
        let eve = Maker::new(&mint, "eve");
        let key = offer(&eve, "2.0", &["song.*"], &[]).unwrap().key;
        add(home, &eve.folder().display().to_string()).unwrap();
        let hers = find(&sources::ask_now(home).unwrap(), "demo", Some(&key), None).unwrap();
        install(ctx, hers.fetch(ctx, &QUIET).unwrap(), &QUIET).unwrap();
        assert_eq!(files.each_ref().map(|file| file.exists()), [false, false, true]);
    }

    #[test]
    fn an_interrupted_try_is_undone_by_whoever_comes_next() {
        let mint = running("interrupted");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        maker.offer("1.0", &good("1.0")).unwrap();
        add(home, &maker.folder().display().to_string()).unwrap();
        let file = attempt_file(home, "demo");
        // What is left when the launcher is killed while it waits for the program.
        let interrupted = |version: &str| {
            maker.offer(version, &good(version)).unwrap();
            let before = (self::version(home, "demo"), records(home).unwrap().pop());
            let fetched = find(&sources::ask_now(home).unwrap(), "demo", None, None).unwrap().fetch(ctx, &QUIET).unwrap();
            std::fs::create_dir_all(home.plugins().join("demo")).unwrap();
            std::fs::rename(fetched.files(), home.plugins().join("demo").join(version)).unwrap();
            let attempt = Attempt { version: version.into(), source: fetched.offer.source.key.clone(), before: before.0, record: before.1, aside: None };
            std::fs::write(&file, serde_json::to_vec(&attempt).unwrap()).unwrap();
            select(home, "demo", Some(version)).unwrap();
            ctx.refresh_plugin("demo", &QUIET).unwrap();
            assert!(exe(ctx).contains(&format!("/{version}/")));
        };
        interrupted("1.0");
        ask(ctx, &QUIET).unwrap();
        assert!(exe(ctx).contains("releases/one/") && records(home).unwrap().is_empty() && !home.plugins().join("demo").exists());

        get(ctx, &QUIET).unwrap();
        assert!(!file.exists());
        interrupted("1.1");
        ask(ctx, &QUIET).unwrap();
        assert!(exe(ctx).contains("/1.0/") && !file.exists() && !home.plugins().join("demo/1.1").exists());
        let record = records(home).unwrap().remove(0);
        assert_eq!((record.version.as_str(), record.failed.unwrap().version.as_str()), ("1.0", "1.1"));
        assert!(!due(home));

        // The list can't be written, as on a full disk.
        let blocked = home.join("config/plugins.tmp-write");
        std::fs::create_dir(&blocked).unwrap();
        assert!(text(get(ctx, &QUIET)).contains("cannot write config/plugins.json"));
        assert!(exe(ctx).contains("/1.0/") && version(home, "demo").as_deref() == Some("1.0"));
        std::fs::remove_dir(&blocked).unwrap();
        settle(ctx, &QUIET);
        assert!(!file.exists());
        get(ctx, &QUIET).unwrap();
        assert!(exe(ctx).contains("/1.1/") && records(home).unwrap()[0].failed.is_none());
    }

    #[test]
    fn an_older_version_can_be_chosen() {
        let mint = Mint::new("older");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        maker.offer("1.4", &good("1.4")).unwrap();
        maker.offer("1.5", BAD).unwrap();
        add(home, &maker.folder().display().to_string()).unwrap();
        assert!(text(get(ctx, &QUIET)).contains("mint plugins install demo --version 1.4"));
        assert!(text(get_version(ctx, Some("1.3"), &QUIET)).contains("only 1.5, 1.4"));
        get_version(ctx, Some("1.4"), &QUIET).unwrap();
        let answers = sources::ask_now(home).unwrap();
        assert!(!update(ctx, &answers, None, false, &QUIET).unwrap().1);
        assert_eq!(version(home, "demo").as_deref(), Some("1.4"));
        maker.offer("1.3", &good("1.3")).unwrap();
        get_version(ctx, Some("1.3"), &QUIET).unwrap();
        assert!(!due(home), "1.5 doesn't come back by itself");
    }

    #[test]
    fn a_program_can_be_a_script() {
        let mint = running("script");
        let (ctx, home) = (&mint.0, &mint.0.home);
        let maker = Maker::new(&mint, "ada");
        // First env, then sh, then something else.
        let script = |version: &str| format!("#!/usr/bin/env sh\n# {version}\nexec '{}' \"$@\"\n", fake().display()).into_bytes();
        maker.offer("1.0", &script("1.0")).unwrap();
        add(home, &maker.folder().display().to_string()).unwrap();
        get(ctx, &QUIET).unwrap();
        let demo = plugins::service("demo");
        let first = ctx.pid(demo).unwrap();
        ctx.start(demo, &QUIET).unwrap();
        assert_eq!(ctx.pid(demo), Some(first), "it is known again");
        maker.offer("1.1", &script("1.1")).unwrap();
        assert!(update(ctx, &sources::ask_now(home).unwrap(), None, false, &QUIET).unwrap().1);
        assert!(!proc::process_alive(first) && ctx.ready(demo));
    }

    #[test]
    fn a_source_can_neither_take_a_number_nor_move_in_silence() {
        let mint = Mint::new("sources");
        let home = &mint.0.home;
        let (ada, eve) = (Maker::new(&mint, "ada"), Maker::new(&mint, "eve"));
        ada.offer("1.0", &good("1.0")).unwrap();
        eve.offer("9.0", &good("9.0")).unwrap();
        for maker in [&ada, &eve] {
            assert_eq!(add(home, &maker.folder().display().to_string()).unwrap(), Added::New);
        }
        let (folder, plugins) = (eve.folder(), [eve.0.join("demo")]);
        assert!(text(build(&Job { name: Some("1".into()), ..eve.job(&folder, &plugins) }, &QUIET)).contains("only a number"));
        // One that is noted already, by whatever means.
        let file = std::fs::read_to_string(home.plugin_sources()).unwrap();
        let (first, second) = file.split_once("eve").unwrap();
        std::fs::write(home.plugin_sources(), format!("{first}eve{}", second.replace("Ada's plugins", "1"))).unwrap();
        let sources = sources::load(home).unwrap();
        assert_eq!((sources[1].name.as_str(), pick(&sources, "1", "mint").unwrap(), pick(&sources, "2", "mint").unwrap()), ("1", 0, 1));
        assert!(pick(&sources, "3", "mint").is_err() && pick(&sources, "0", "mint").is_err());

        // A signature broken into lines, as `base64` writes it.
        let signature = ada.folder().join(sources::SIGNATURE);
        let mut text = std::fs::read_to_string(&signature).unwrap();
        text.insert(76, '\n');
        std::fs::write(&signature, text).unwrap();
        let copy = home.join("copy");
        std::fs::rename(ada.folder(), &copy).unwrap();
        let offer = sources::Offer::look(home, &copy.display().to_string(), None).unwrap();
        assert!(offer.lines()[0].contains(&ada.folder().display().to_string()) && offer.question().contains("instead"));
        assert_eq!(offer.add(home).unwrap(), Added::Moved);

        // A pipe nobody writes to doesn't keep anybody waiting.
        std::fs::remove_file(copy.join(sources::LIST)).unwrap();
        proc::capture(std::process::Command::new("mkfifo").arg(copy.join(sources::LIST))).unwrap();
        assert!(self::text(sources::Offer::look(home, &copy.display().to_string(), None)).contains("is not a file"));
    }

    #[test]
    fn a_package_can_hold_the_pages_of_a_feature() {
        let dir = std::env::temp_dir().join(format!("mint-unpack-pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let json = br#"{"id":"demo","name":"Demo","version":"1","protocol":2,"does":[],"runs_for":[],"program":"demo"}"#;
        let file = dir.join("package");
        let page = dir.join("page.js");
        std::fs::write(&page, "1").unwrap();
        let web = |name: &str| [(name.to_owned(), page.clone())];
        pack(&file, json, "demo", &b"program"[..], &web("web/a/page.js")).unwrap();
        let to = dir.join("with-pages");
        unpack(&file, &to, 1 << 20).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("web/a/page.js")).unwrap(), "1");
        for name in ["web/../page.js", "web/page.exe", "web/.page.js", "web//page.js", "webpage.js", "web/a/b/c/d/page.js"] {
            pack(&file, json, "demo", &b"program"[..], &web(name)).unwrap();
            assert!(unpack(&file, &dir.join("refused"), 1 << 20).is_err(), "{name}");
        }
    }

    #[test]
    fn a_package_holds_one_program_and_its_description() {
        use zip::write::SimpleFileOptions;
        let dir = std::env::temp_dir().join(format!("mint-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let json = br#"{"id":"demo","name":"Demo","version":"1","protocol":2,"does":[],"runs_for":[],"program":"demo"}"#;
        let (file, to) = (dir.join("package"), dir.join("deep/to"));
        let opened = |limit: u64| {
            let _ = std::fs::remove_dir_all(&to);
            let result = unpack(&file, &to, limit);
            assert!(!dir.join("deep/evil").exists() && !dir.join("evil").exists());
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
            result
        };
        pack(&file, json, "demo", &b"program"[..], &[]).unwrap();
        assert_eq!(opened(7).unwrap().program(), "demo");
        assert_eq!(std::fs::metadata(dir.join("deep/to/bin/demo")).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(text(opened(6)).contains("too large"));
        // 64 MB of nothing, in a few KB.
        pack(&file, json, "demo", std::io::repeat(0).take(64 << 20), &[]).unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() < 1 << 20);
        assert!(text(opened(1 << 20)).contains("too large"));
        assert_eq!(std::fs::metadata(dir.join("deep/to/bin/demo")).unwrap().len(), (1 << 20) + 1, "it stopped there");
        pack(&file, &json.repeat(1000), "demo", &b"program"[..], &[]).unwrap();
        assert!(text(opened(7)).contains("too large"));
        pack(&file, json, "other", &b"program"[..], &[]).unwrap();
        assert!(text(opened(7)).contains("it has no bin/demo"));
        pack(&file, &String::from_utf8_lossy(json).replace("\"demo\"}", "\"../../evil\"}").into_bytes(), "../../evil", &b"program"[..], &[]).unwrap();
        assert!(text(opened(7)).contains("program"));

        let zip = |files: &[(&str, bool)]| {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
            for (name, link) in files {
                match link {
                    true => zip.add_symlink(*name, "/etc/passwd", SimpleFileOptions::default()).unwrap(),
                    false => {
                        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                        zip.write_all(if *name == "plugin.json" { json } else { b"program" }).unwrap();
                    }
                }
            }
            zip.finish().unwrap();
        };
        for files in [
            &[("plugin.json", false), ("bin/demo", false), ("../evil", false)][..],
            &[("plugin.json", false), ("../evil", false)],
            &[("plugin.json", false), ("/evil", false)],
            &[("plugin.json", false), ("bin/demo", true)],
            &[("plugin.json", true), ("bin/demo", false)],
            &[("plugin.json", false), ("bin/demo/", false)],
            &[("plugin.json", false)],
        ] {
            zip(files);
            assert!(opened(7).is_err(), "{files:?}");
        }
        zip(&[("plugin.json", false), ("bin/demo", false)]);
        opened(7).unwrap();
        let mut made = zip::ZipWriter::new_append(std::fs::File::options().read(true).write(true).open(&file).unwrap()).unwrap();
        made.add_directory("bin", SimpleFileOptions::default()).unwrap();
        made.finish().unwrap();
        opened(7).expect("as other tools make it");
        pack(&file, &String::from_utf8_lossy(json).replace("\"runs_for\":[]", "\"runs_for\":[\"\\u001b[2J\"]").into_bytes(), "demo", &b"program"[..], &[]).unwrap();
        let error = text(opened(7));
        assert!(error.contains("unknown variant") && !error.contains('\u{1b}'), "{error:?}");
        std::fs::write(&file, "no zip").unwrap();
        assert!(opened(7).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
