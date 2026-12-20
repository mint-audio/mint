//! Copies of the databases and keys: one a night, one before every change of release, and the way
//! back. Restoring loads a copy next to the live databases and swaps names, so nothing is dropped
//! before the copy has proven to work.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::builder::now;
use crate::config::{Secrets, Settings};
use crate::paths::{self, Home};
use crate::proc;
use crate::report::Reporter;
use crate::services::{self, Ctx, Svc};
use crate::update::{self, RealOps, UpdateOps};

const DATABASES: [&str; 2] = ["mint", "mint_catalog"];
/// Nightly copies kept in each place.
const KEEP: usize = 7;
/// `mint.env` holds the key that opens encrypted columns, so it travels with the databases.
const CONFIG: [&str; 7] = [
    "mint.env",
    "mint.toml",
    "admin-password",
    "cloudflared-token",
    "youtube-cookies.txt",
    // Where plugins come from and which are installed. The programs themselves are fetched again.
    "plugin-sources.json",
    "plugins.json",
];
/// Each plugin's sign-in, by where it is in the Mint folder.
const ACCOUNTS: &str = "plugin-accounts.json";
const MUSIC: &str = "music";
/// The data of each feature, `plugin-data.<id>.zip`. Flat, as a copy holds files and no folders.
const DATA: (&str, &str) = ("plugin-data.", ".zip");
/// How much of that is saved for one plugin.
const DATA_LIMIT: u64 = 1 << 30;
/// In a copy without it: the plugin had data, and it was left out.
const LEFT_OUT: &str = "left-out";
const HOUR: u64 = 3600;
pub const SPARE_BYTES: u64 = 256 << 20;

/// What the last nightly copies did. The Health page reads it too (`MINT_BACKUP_STATUS`).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub tried: Option<u64>,
    pub saved: Option<u64>,
    pub error: Option<String>,
    pub copy_error: Option<String>,
    /// Data of plugins that is too large or can't be read.
    pub left_out: Option<String>,
}

impl Status {
    pub fn load(home: &Home) -> Self {
        std::fs::read_to_string(home.backup_status())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn store(&self, home: &Home) {
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = paths::write_private(&home.backup_status(), &text, 0o600);
        }
    }

    pub fn summary(&self, now: u64) -> String {
        let mut text = match self.saved {
            Some(at) => format!("last {} ago", age(at, now)),
            None => "none yet (nightly needs `mint service install`; `mint backup` makes one now)"
                .into(),
        };
        if let Some(error) = &self.error {
            text.push_str(&format!("; the latest try failed: {error}"));
        }
        if let Some(error) = &self.copy_error {
            text.push_str(&format!("; the second copy failed: {error}"));
        }
        if let Some(left_out) = &self.left_out {
            text.push_str(&format!("; left out: {left_out}"));
        }
        text
    }

    /// In the quiet hour, or as soon as possible when a night was missed. Not again within an hour.
    pub fn due(&self, now: u64, quiet: bool) -> bool {
        if self.tried.is_some_and(|at| now.abs_diff(at) < HOUR) {
            return false;
        }
        self.saved.map_or(true, |at| {
            now.abs_diff(at) >= if quiet { 20 * HOUR } else { 36 * HOUR }
        })
    }
}

pub fn age(at: u64, now: u64) -> String {
    let minutes = now.saturating_sub(at) / 60;
    let (count, unit) = match minutes {
        0..=59 => (minutes, "minute"),
        60..=2879 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// Local date and time, plus how long ago that was.
pub fn when(at: u64, now: u64) -> String {
    let tm = unsafe {
        let at = at as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} ({} ago)",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        age(at, now)
    )
}

/// The time in a copy's folder name, `<unix seconds>-<release>`. Nothing else is ever pruned.
pub fn made_at(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    let (time, label) = name.split_once('-')?;
    (time.len() >= 9 && !label.is_empty() && !label.contains('.'))
        .then(|| time.parse().ok())
        .flatten()
}

/// Copies in `parent`, newest first.
fn copies(parent: &Path) -> Vec<(u64, PathBuf)> {
    let mut found: Vec<_> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| Some((made_at(&path)?, path)))
        .collect();
    found.sort();
    found.reverse();
    found
}

/// Newest copy whose label is exactly `label`.
pub fn latest(parent: &Path, label: &str) -> Option<PathBuf> {
    copies(parent)
        .into_iter()
        .map(|(_, path)| path)
        .find(|path| {
            let name = path.file_name().and_then(|n| n.to_str());
            name.and_then(|n| n.split_once('-'))
                .is_some_and(|(_, l)| l == label)
        })
}

/// Keeps `keep` copies, always including `protect`, and clears what an interrupted one left.
pub fn prune(parent: &Path, keep: usize, protect: &[PathBuf]) {
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "partial")
            && made_at(&path.with_extension("")).is_some()
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    let name = |path: &PathBuf| path.file_name().map(|n| n.to_string_lossy().into_owned());
    let all = copies(parent)
        .into_iter()
        .filter_map(|(at, path)| Some((name(&path)?, at)))
        .collect();
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let protect: Vec<String> = protect
        .iter()
        .filter(|path| path.parent().and_then(real) == real(parent))
        .filter_map(name)
        .collect();
    for name in update::prune_plan(all, &protect, keep) {
        let _ = std::fs::remove_dir_all(parent.join(name));
    }
}

/// The label of a copy made now: the release whose data it is.
pub fn label(home: &Home) -> String {
    update::current_info(home).map_or("none".into(), |r| r.short().to_string())
}

pub fn require_space(dir: &Path, needed: u64) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Ok(());
    }
    let free = stat.f_bavail as u64 * stat.f_frsize as u64;
    if free < needed {
        bail!(
            "not enough free disk space: {} MB needed, {} MB free",
            needed >> 20,
            free >> 20
        );
    }
    Ok(())
}

pub fn live_bytes(ctx: &Ctx) -> u64 {
    ctx.psql(
        "postgres",
        "SELECT coalesce(sum(pg_database_size(datname)),0)::bigint FROM pg_database WHERE datname IN ('mint','mint_catalog')",
    )
    .ok()
    .and_then(|text| text.trim().parse().ok())
    .unwrap_or(0)
}

/// Saves both databases and the keys into `parent`. The folder only gets its name once complete.
pub fn save(ctx: &Ctx, parent: &Path, label: &str, reporter: &Reporter) -> Result<PathBuf> {
    // What features keep is mostly packed already, such as pictures.
    let sizes = plugin_data(&ctx.home).into_iter().filter_map(|(_, dir)| Some(data_files(&dir).ok()?.1));
    require_space(parent, live_bytes(ctx) / 2 + sizes.filter(|size| *size <= DATA_LIMIT).sum::<u64>() + SPARE_BYTES)?;
    let mut at = now();
    let mut dir = parent.join(format!("{at}-{label}"));
    while dir.exists() {
        at += 1;
        dir = parent.join(format!("{at}-{label}"));
    }
    let partial = parent.join(format!("{at}-{label}.partial"));
    reporter.step(format!(
        "Saving a copy of the databases to {}",
        dir.display()
    ));
    let result = (|| {
        std::fs::create_dir(&partial)?;
        paths::set_mode(&partial, 0o700)?;
        for db in DATABASES {
            let file = partial.join(format!("{db}.dump"));
            let mut cmd = ctx.pg_tool_command("pg_dump")?;
            cmd.args(["-Fc", "-d", db, "-f"]).arg(&file);
            proc::capture(&mut cmd).with_context(|| format!("pg_dump {db} failed"))?;
            paths::set_mode(&file, 0o600)?;
        }
        check(ctx, &partial)?;
        for name in CONFIG {
            match std::fs::read(ctx.home.config_dir().join(name)) {
                Ok(bytes) => paths::write_private(&partial.join(name), &bytes, 0o600)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).with_context(|| format!("cannot read {name}")),
            }
        }
        let accounts = plugin_accounts(&ctx.home);
        if !accounts.is_empty() {
            paths::write_private(&partial.join(ACCOUNTS), &serde_json::to_vec(&accounts)?, 0o600)?;
        }
        for (id, dir) in plugin_data(&ctx.home) {
            // One plugin's trouble must not cost the copy of everything else.
            let file = partial.join(data_file(&id));
            if let Err(error) = pack_data(&dir, &file, DATA_LIMIT).and_then(|()| Ok(paths::set_mode(&file, 0o600)?)) {
                let _ = std::fs::remove_file(&file);
                paths::write_private(&file.with_extension(LEFT_OUT), format!("{error:#}").as_bytes(), 0o600)?;
                reporter.line(format!("The data of the plugin {id} was left out: {error:#}"));
            }
        }
        std::fs::rename(&partial, &dir)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    result.map(|_| dir)
}

/// The sign-ins of the installed plugins that have one.
fn plugin_accounts(home: &Home) -> BTreeMap<PathBuf, Vec<u8>> {
    let files = crate::plugins::installed(home).into_iter().filter_map(|plugin| Some(plugin.account?.file));
    files.filter_map(|file| Some((file.clone(), std::fs::read(home.root.join(file)).ok()?))).collect()
}

/// The folders with what features keep, also of those that were removed and may come back.
fn plugin_data(home: &Home) -> Vec<(String, PathBuf)> {
    let entries = std::fs::read_dir(home.plugin_data()).into_iter().flatten().flatten();
    let mut all: Vec<(String, PathBuf)> = entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Some((entry.file_name().into_string().ok().filter(|id| crate::plugins::plain(id))?, entry.path())))
        .collect();
    all.sort();
    all
}

fn data_file(id: &str) -> String {
    format!("{}{id}{}", DATA.0, DATA.1)
}

/// What is saved of a data folder, by its name in the copy: all plain files in it, or only those in its
/// folder `backup` if it has one. With the size of all of it.
fn data_files(dir: &Path) -> Result<(BTreeMap<String, PathBuf>, u64)> {
    let own = dir.join("backup");
    let root = if own.symlink_metadata().is_ok_and(|own| own.is_dir()) { own } else { dir.to_path_buf() };
    let (mut files, mut bytes, mut folders) = (BTreeMap::new(), 0, vec![(String::new(), root)]);
    while let Some((before, folder)) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries.flatten() {
            let (Ok(name), Ok(kind)) = (entry.file_name().into_string(), entry.file_type()) else { continue };
            let name = format!("{before}{name}");
            if kind.is_dir() {
                folders.push((format!("{name}/"), entry.path()));
            } else if kind.is_file() {
                bytes += entry.metadata().map_or(0, |data| data.len());
                files.insert(name, entry.path());
            }
        }
    }
    Ok((files, bytes))
}

/// The plugin runs meanwhile; its maker keeps every file whole at any moment, or puts finished copies
/// into `backup/`.
fn pack_data(dir: &Path, to: &Path, limit: u64) -> Result<()> {
    let (files, bytes) = data_files(dir)?;
    if bytes > limit {
        bail!("it has {} MB, and up to {} are saved", bytes >> 20, limit >> 20);
    }
    let mut zip = zip::ZipWriter::new(std::fs::File::create(to)?);
    for (name, path) in files {
        let file = match std::fs::File::open(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            file => file?,
        };
        zip.start_file(name, zip::write::SimpleFileOptions::default())?;
        std::io::copy(&mut std::io::Read::take(file, limit), &mut zip)?;
    }
    Ok(zip.finish()?.sync_all()?)
}

/// Unpacks a data folder into the new folder `to`.
fn unpack_data(from: &Path, to: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(from)?)?;
    let mut left = DATA_LIMIT;
    std::fs::create_dir_all(to)?;
    paths::set_mode(to, 0o700)?;
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        let name = PathBuf::from(entry.name());
        let inside = name.components().next().is_some() && name.components().all(|part| matches!(part, std::path::Component::Normal(_)));
        let plain = entry.is_file() && entry.unix_mode().is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000));
        if !inside || !plain {
            bail!("{:?} in it leads outside or is no plain file", entry.name());
        }
        let path = to.join(name);
        std::fs::create_dir_all(path.parent().context("just joined")?)?;
        let mut file = std::fs::File::create_new(&path)?;
        let written = std::io::copy(&mut std::io::Read::take(entry, left + 1), &mut file)?;
        left = left.checked_sub(written).context("there is more in it than Mint saves")?;
        file.sync_all()?;
    }
    Ok(())
}

/// Whether both dumps are there and PostgreSQL recognises them.
pub fn check(ctx: &Ctx, dir: &Path) -> Result<()> {
    for db in DATABASES {
        let file = dir.join(format!("{db}.dump"));
        if !file.is_file() {
            bail!("{} is missing", file.display());
        }
        let mut cmd = ctx.pg_tool_command("pg_restore")?;
        cmd.arg("--list").arg(&file);
        proc::capture(&mut cmd).with_context(|| format!("{} can't be read", file.display()))?;
    }
    Ok(())
}

/// The nightly copy, also `mint backup`. Keeps going without the operations lock: PostgreSQL gives
/// a dump one consistent moment, and copying music to a slow drive must not block anything else.
pub fn run(ctx: &Ctx, reporter: &Reporter) -> Result<PathBuf> {
    let home = &ctx.home;
    let mut status = Status::load(home);
    let dir = {
        let _lock = proc::lock(&home.backup_lock(), "backup")?;
        status.tried = Some(now());
        let saved = save(ctx, &home.nightly(), &label(home), reporter);
        match &saved {
            Ok(_) => {
                status.saved = status.tried;
                status.error = None;
                let out = |saved: &Path| plugin_data(home).into_iter().map(|(id, _)| id).filter(|id| !saved.join(data_file(id)).exists()).collect::<Vec<_>>();
                let out = saved.as_ref().map(|saved| out(saved)).unwrap_or_default();
                status.left_out = (!out.is_empty()).then(|| format!("data of plugins ({})", out.join(", ")));
                // Replaced below; stays if this process ends before the copy does.
                status.copy_error = (!ctx.settings.backups.copy_to.trim().is_empty())
                    .then(|| "it was interrupted".into());
                prune(&home.nightly(), KEEP, &[]);
            }
            Err(error) => status.error = Some(format!("{error:#}")),
        }
        status.store(home);
        saved?
    };
    if status.copy_error.is_some() {
        let copied = copy_out(ctx, &dir, reporter);
        status.copy_error = copied.as_ref().err().map(|error| format!("{error:#}"));
        status.store(home);
        copied.context("the backup was saved, but the second copy failed")?;
    }
    Ok(dir)
}

/// Copies a finished backup and the downloaded music to the owner's second folder.
fn copy_out(ctx: &Ctx, dir: &Path, reporter: &Reporter) -> Result<()> {
    let _lock = proc::lock(&ctx.home.run().join("backup-copy.lock"), "backup copy")?;
    let to = PathBuf::from(ctx.settings.backups.copy_to.trim());
    // Never created here: an unplugged drive would silently fill the system disk instead.
    let Ok(real) = std::fs::canonicalize(&to) else {
        bail!("{} is not there; is the drive connected?", to.display());
    };
    if real.starts_with(std::fs::canonicalize(&ctx.home.root)?) {
        bail!(
            "{} is inside the Mint folder; choose another drive",
            to.display()
        );
    }
    reporter.step(format!("Copying the backup to {}", to.display()));
    let name = dir
        .file_name()
        .context("bad backup folder")?
        .to_string_lossy();
    let partial = to.join(format!("{name}.partial"));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir(&partial)?;
    // FAT and exFAT drives have no permissions to set.
    let _ = paths::set_mode(&partial, 0o700);
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        copy_file(&entry.path(), &partial.join(entry.file_name()))?;
    }
    std::fs::rename(&partial, to.join(&*name))?;
    prune(&to, KEEP, &[]);
    let added = add_music(&ctx.home.acquired(), &to.join(MUSIC))?;
    reporter.line(format!("  Songs copied: {added}"));
    Ok(())
}

/// Contents only: `std::fs::copy` also sets permissions, which FAT and exFAT drives refuse.
fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let copied = (|| {
        let mut source = std::fs::File::open(from)?;
        let mut file = std::fs::File::create(to)?;
        std::io::copy(&mut source, &mut file)?;
        file.sync_all()
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied.with_context(|| format!("cannot copy to {}", to.display()))
}

/// Copies songs `to` doesn't have yet. Never deletes there: a song missing here may be the loss
/// the copy is for. Videos are left out; they are fetched again when someone watches.
fn add_music(from: &Path, to: &Path) -> Result<usize> {
    std::fs::create_dir_all(to)?;
    let mut added = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (kind, name) = (entry.file_type()?, entry.file_name());
        let text = name.to_string_lossy();
        if text.starts_with('.') || text.ends_with(".partial") || text.ends_with(".mp4") {
            continue;
        }
        let dest = to.join(&name);
        if kind.is_dir() {
            added += add_music(&entry.path(), &dest)?;
        } else if kind.is_file() {
            // Gone again since the folder was read.
            let Ok(size) = entry.metadata().map(|m| m.len()) else {
                continue;
            };
            if std::fs::metadata(&dest).is_ok_and(|m| m.len() == size) {
                continue;
            }
            require_space(to, size + SPARE_BYTES)?;
            let partial = to.join(format!("{text}.partial"));
            match copy_file(&entry.path(), &partial) {
                Err(_) if !entry.path().exists() => continue,
                copied => copied?,
            }
            std::fs::rename(&partial, &dest)?;
            added += 1;
        }
    }
    Ok(added)
}

// ----- putting a copy back ----------------------------------------------------------

/// A copy loaded as `mint_new` and `mint_catalog_new`, next to the live databases.
pub struct Loaded<'a> {
    ctx: &'a Ctx,
    /// Suffix of the replaced databases; unique, so a kept one is never in the way.
    before: String,
}

impl<'a> Loaded<'a> {
    pub fn load(ctx: &'a Ctx, dir: &Path, reporter: &Reporter) -> Result<Self> {
        check(ctx, dir)?;
        ctx.ensure_databases(reporter)?;
        let dumps: u64 = DATABASES
            .iter()
            .filter_map(|db| std::fs::metadata(dir.join(format!("{db}.dump"))).ok())
            .map(|m| m.len())
            .sum();
        let loaded = Self {
            ctx,
            before: format!("before_{}", now()),
        };
        loaded.drop_all("new")?;
        require_space(
            &ctx.home.data(),
            live_bytes(ctx).max(dumps * 4) + SPARE_BYTES,
        )?;
        reporter.step(format!("Loading the copy in {}", dir.display()));
        for db in DATABASES {
            let result = ctx
                .psql("postgres", &format!("CREATE DATABASE {db}_new OWNER mint"))
                .and_then(|_| {
                    let mut cmd = ctx.pg_tool_command("pg_restore")?;
                    cmd.args(["--no-owner", "-d", &format!("{db}_new")])
                        .arg(dir.join(format!("{db}.dump")));
                    proc::capture(&mut cmd)
                })
                // Fresh tables have no statistics, and large libraries are slow without them.
                .and_then(|_| ctx.psql(&format!("{db}_new"), "ANALYZE"));
            if let Err(error) = result {
                let _ = loaded.drop_all("new");
                return Err(error.context(format!("the copy of {db} could not be loaded")));
            }
        }
        if let Err(error) = loaded.fit_files() {
            let _ = loaded.drop_all("new");
            return Err(error.context("the copy's songs could not be matched to this Mint folder"));
        }
        Ok(loaded)
    }

    /// The database names downloaded files by their full path, so a copy from a Mint folder
    /// elsewhere needs this one's. Videos that aren't here are fetched again when wanted.
    fn fit_files(&self) -> Result<()> {
        let (ctx, db) = (self.ctx, "mint_new");
        let has = |table: &str| -> Result<bool> {
            let sql = format!("SELECT to_regclass('public.{table}') IS NOT NULL");
            Ok(ctx.psql(db, &sql)? == "t")
        };
        let acquired = ctx.home.acquired();
        let root = acquired.display().to_string().replace('\'', "''");
        let moved = |table: &str, column: &str| {
            format!(
                "UPDATE {table} SET {column} = '{root}/' || substring({column} from '/data/music/acquired/(.*)$') \
                 WHERE {column} LIKE '%/data/music/acquired/%' AND NOT starts_with({column}, '{root}/')"
            )
        };
        if has("tracks")? {
            ctx.psql(db, &moved("tracks", "file_path"))?;
            ctx.psql(db, &moved("tracks", "existing_file_path"))?;
        }
        if has("music_videos")? {
            ctx.psql(db, &moved("music_videos", "file_path"))?;
            let ready = ctx.psql(
                db,
                "SELECT track_id, file_path FROM music_videos WHERE state = 'ready'",
            )?;
            let gone: Vec<String> = ready
                .lines()
                .filter_map(|line| line.split_once('|'))
                .filter(|(_, path)| !Path::new(path).is_file())
                .map(|(id, _)| format!("'{id}'"))
                .collect();
            for ids in gone.chunks(1000) {
                let ids = ids.join(",");
                ctx.psql(db, &format!("UPDATE music_videos SET state = 'available', file_path = NULL WHERE track_id IN ({ids})"))?;
            }
        }
        Ok(())
    }

    fn drop_all(&self, suffix: &str) -> Result<()> {
        for db in DATABASES {
            self.ctx.psql(
                "postgres",
                &format!("DROP DATABASE IF EXISTS {db}_{suffix} WITH (FORCE)"),
            )?;
        }
        Ok(())
    }

    /// Renames both databases in one transaction, so they never come from different moments.
    fn rename(&self, aside: &str, into_place: &str) -> Result<()> {
        let sql: String = DATABASES
            .iter()
            .map(|db| {
                format!(
                    "ALTER DATABASE {db} RENAME TO {db}_{aside}; ALTER DATABASE {db}_{into_place} RENAME TO {db}; "
                )
            })
            .collect();
        // A nightly dump may connect again in between; the next try ends that one too.
        let mut tries = 0;
        loop {
            let result = self
                .ctx
                .psql(
                    "postgres",
                    "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE datname ~ '^mint(_catalog)?(_new|_before_[0-9]+)?$'",
                )
                .and_then(|_| self.ctx.psql("postgres", &sql));
            tries += 1;
            match result {
                Ok(_) => return Ok(()),
                Err(error) if tries == 3 => {
                    return Err(error.context("the databases could not be swapped"))
                }
                Err(_) => {}
            }
        }
    }

    pub fn swap(&self) -> Result<()> {
        self.rename(&self.before, "new")
    }

    pub fn swap_back(&self) -> Result<()> {
        self.rename("new", &self.before)
    }

    /// Drops the replaced databases, or says where they are if they exist nowhere else.
    pub fn done(&self, saved: bool, reporter: &Reporter) {
        if !saved {
            reporter.line(format!(
                "The replaced databases could not be saved to a file, so they were kept in PostgreSQL as mint_{0} and mint_catalog_{0}.",
                self.before
            ));
        } else if let Err(error) = self.drop_all(&self.before) {
            reporter.line(format!("The replaced databases are still there: {error:#}"));
        }
    }

    fn discard(&self) {
        let _ = self.drop_all("new");
    }
}

/// Side effects of replacing the data, abstracted so the order can be tested with fakes.
trait ReplaceOps {
    /// Everything that can fail without touching the running server.
    fn prepare(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn save_today(&mut self) -> Result<()>;
    fn change(&mut self) -> Result<()>;
    fn undo(&mut self) -> Result<()>;
    /// Starts Mint and checks that it works.
    fn start(&mut self) -> Result<()>;
    fn finish(&mut self);
}

fn replace_with(ops: &mut dyn ReplaceOps) -> Result<()> {
    ops.prepare().context("nothing was changed")?;
    let ready = ops.stop().and_then(|_| ops.save_today());
    if let Err(error) = ready {
        ops.undo()?;
        return Err(match ops.start() {
            Ok(()) => error.context("nothing was changed"),
            Err(start) => error.context(format!(
                "nothing was changed, but Mint did not start again: {start:#}"
            )),
        });
    }
    if let Err(error) = ops.change().and_then(|_| ops.start()) {
        let _ = ops.stop();
        ops.undo()
            .with_context(|| format!("Mint did not work afterwards ({error:#}) and is stopped"))?;
        return Err(match ops.start() {
            Ok(()) => error.context("that didn't work, so everything was put back as it was"),
            Err(start) => error.context(format!(
                "everything was put back as it was, but Mint did not start again: {start:#}"
            )),
        });
    }
    ops.finish();
    Ok(())
}

struct Replace<'a> {
    real: RealOps<'a>,
    /// The copy to put back; none keeps today's data.
    dir: Option<&'a Path>,
    /// Going back a release, which must not start without a saved copy of today.
    to: Option<PathBuf>,
    from: Option<PathBuf>,
    loaded: Option<Loaded<'a>>,
    /// The copy's settings, when they are wanted too.
    settings: Option<Settings>,
    saved: Option<PathBuf>,
    swapped: bool,
    /// Config files as they were, to undo.
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// Data folders of plugins that were replaced, and where the old ones are.
    data: Vec<(PathBuf, PathBuf)>,
}

impl Replace<'_> {
    fn write(&mut self, path: PathBuf, bytes: &[u8]) -> Result<()> {
        let before = match path.exists() {
            true => Some(std::fs::read(&path)?),
            false => None,
        };
        self.files.push((path.clone(), before));
        paths::write_private(&path, bytes, 0o600)?;
        Ok(())
    }

    /// What features keep goes back together with the members it belongs to: where the copy has nothing
    /// of a plugin, the plugin begins anew, as Mint doesn't know any more whose its data is. A copy that
    /// can't be used, or that was made without it, changes nothing for its plugin.
    fn restore_data(&mut self, dir: &Path) -> Result<()> {
        let home = self.real.ctx.home.clone();
        let aside = |id: &str| home.plugin_data().join(format!(".before-{}-{id}", now()));
        for (id, to) in plugin_data(&home) {
            let file = dir.join(data_file(&id));
            if file.exists() {
                continue;
            }
            if file.with_extension(LEFT_OUT).exists() {
                self.real.reporter.line(format!("The copy was made without the data of the plugin {id}, so what is there now stays. It can have members in it that the copy doesn't know."));
                continue;
            }
            let old = aside(&id);
            std::fs::rename(&to, &old)?;
            self.data.push((to, old));
        }
        for entry in std::fs::read_dir(dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let id = name.strip_prefix(DATA.0).and_then(|name| name.strip_suffix(DATA.1)).filter(|id| crate::plugins::plain(id));
            let Some(id) = id else { continue };
            // Names that no plugin can have.
            let (to, new) = (home.plugin_data().join(id), home.plugin_data().join(format!(".new-{id}")));
            let old = aside(id);
            let _ = std::fs::remove_dir_all(&new);
            if let Err(error) = unpack_data(&entry.path(), &new) {
                let _ = std::fs::remove_dir_all(&new);
                self.real.reporter.line(format!("The saved data of the plugin {id} could not be used, so what is there stays: {error:#}"));
                continue;
            }
            if to.exists() {
                std::fs::rename(&to, &old)?;
            }
            self.data.push((to.clone(), old));
            std::fs::rename(&new, &to)?;
        }
        Ok(())
    }

    /// Accounts need the keys they were saved with; this machine's own passwords stay.
    fn restore_config(&mut self, dir: &Path) -> Result<()> {
        let home = self.real.ctx.home.clone();
        // Another tunnel's settings are no use with this one's token.
        let tunnel = (self.settings.as_ref())
            .is_some_and(|theirs| theirs.tunnel != self.real.ctx.settings.tunnel);
        if let Ok(saved) = std::fs::read_to_string(dir.join("mint.env")) {
            let current = std::fs::read_to_string(home.secrets_file())?;
            self.write(home.secrets_file(), merge_env(&current, &saved)?.as_bytes())?;
        }
        // Merged, as a new Mint has the free music plugin by now and the others come from elsewhere.
        if let Some(bytes) = std::fs::read(dir.join("plugin-sources.json")).ok().filter(|_| home.plugin_sources().exists()) {
            match crate::sources::with_those_of(&home, &bytes) {
                Ok(all) => self.write(home.plugin_sources(), &all)?,
                Err(error) => self.real.reporter.line(format!("{error:#}")),
            }
        }
        for (name, path, replace) in [
            ("admin-password", home.admin_password_file(), true),
            ("cloudflared-token", home.tunnel_token_file(), tunnel),
            ("youtube-cookies.txt", home.youtube_cookies(), false),
            ("plugin-sources.json", home.plugin_sources(), false),
            ("plugins.json", home.plugin_list(), false),
        ] {
            if let Some(bytes) = std::fs::read(dir.join(name))
                .ok()
                .filter(|_| replace || !path.exists())
            {
                self.write(path, &bytes)?;
            }
        }
        // Each plugin's sign-in goes back where it was, unless there is one already.
        if let Ok(text) = std::fs::read(dir.join(ACCOUNTS)) {
            match serde_json::from_slice::<BTreeMap<PathBuf, Vec<u8>>>(&text) {
                Ok(saved) => {
                    for (file, bytes) in saved {
                        let path = home.root.join(&file);
                        let inside = file.components().all(|part| matches!(part, std::path::Component::Normal(_)));
                        if !inside || path.symlink_metadata().is_ok() {
                            continue;
                        }
                        if let Some(folder) = path.parent() {
                            std::fs::create_dir_all(folder)?;
                        }
                        self.write(path, &bytes)?;
                    }
                }
                Err(_) => self.real.reporter.line(format!("The plugins' sign-ins in {ACCOUNTS} could not be read, so they stay out.")),
            }
        }
        if let Some(settings) = self.settings.clone() {
            // The next start brings the tunnel up again if these settings have one.
            self.real.ctx.stop(Svc::Cloudflared, self.real.reporter)?;
            self.write(home.settings_file(), settings.render()?.as_bytes())?;
        }
        Ok(())
    }
}

impl ReplaceOps for Replace<'_> {
    fn prepare(&mut self) -> Result<()> {
        self.from = self.real.current();
        if let Some(dir) = self.dir {
            self.loaded = Some(Loaded::load(self.real.ctx, dir, self.real.reporter)?);
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.real.stop_app()
    }

    fn save_today(&mut self) -> Result<()> {
        let ctx = self.real.ctx;
        let home = &ctx.home;
        let mut name = label(home);
        if self.to.is_none() {
            // Not what that release had when an update left it, so a rollback must not pick it.
            name.push_str("-before-restore");
        }
        match save(ctx, &home.backups(), &name, self.real.reporter) {
            Ok(dir) => self.saved = Some(dir),
            Err(error) if self.to.is_some() => {
                return Err(error.context("today's data could not be saved"))
            }
            // Broken databases may be why someone restores: keep them instead.
            Err(error) => self
                .real
                .reporter
                .line(format!("Today's data could not be saved: {error:#}")),
        }
        Ok(())
    }

    fn change(&mut self) -> Result<()> {
        if let Some(to) = self.to.clone() {
            self.real.switch(&to)?;
        } else if let Some(dir) = self.dir {
            self.restore_config(dir)?;
        }
        if let Some(loaded) = &self.loaded {
            loaded.swap()?;
            self.swapped = true;
        }
        if let Some(dir) = self.dir {
            self.restore_data(dir)?;
        }
        Ok(())
    }

    fn undo(&mut self) -> Result<()> {
        if let Some(loaded) = &self.loaded {
            if self.swapped {
                loaded.swap_back()?;
                self.swapped = false;
            }
            loaded.discard();
        }
        if let Some(from) = self
            .from
            .clone()
            .filter(|_| self.real.current() != self.from)
        {
            self.real.switch(&from)?;
        }
        let tunnel = self.settings.is_some() && !self.files.is_empty();
        for (path, before) in std::mem::take(&mut self.files) {
            match before {
                Some(bytes) => paths::write_private(&path, &bytes, 0o600)?,
                None if path.exists() => std::fs::remove_file(&path)?,
                None => {}
            }
        }
        for (path, before) in std::mem::take(&mut self.data) {
            if path.exists() {
                std::fs::remove_dir_all(&path)?;
            }
            if before.exists() {
                std::fs::rename(&before, &path)?;
            }
        }
        if tunnel {
            self.real.ctx.stop(Svc::Cloudflared, self.real.reporter)?;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        self.real.start_app()?;
        self.real.healthy()
    }

    fn finish(&mut self) {
        if let Some(loaded) = &self.loaded {
            loaded.done(self.saved.is_some(), self.real.reporter);
        }
        for (path, before) in &self.data {
            // Today's copy may be without it, as when it was too large.
            let id = path.file_name().unwrap_or_default().to_string_lossy();
            if self.saved.as_ref().is_some_and(|saved| saved.join(data_file(&id)).is_file()) {
                let _ = std::fs::remove_dir_all(before);
            } else if before.exists() {
                self.real.reporter.line(format!("The data that was in {} before is in {}.", path.display(), before.display()));
            }
        }
        let keep: Vec<PathBuf> = self
            .saved
            .iter()
            .cloned()
            .chain(self.dir.map(Path::to_path_buf))
            .collect();
        update::prune_backups(&self.real.ctx.home, keep);
    }
}

/// Puts the data in `dir` back, on release `to` if given. Today's data is saved first, and all of it
/// comes back if Mint doesn't run afterwards. The caller holds the operations lock.
/// Returns where today's data was saved.
pub fn replace(
    ctx: &Ctx,
    dir: Option<&Path>,
    settings: Option<Settings>,
    to: Option<PathBuf>,
    reporter: &Reporter,
) -> Result<Option<PathBuf>> {
    let _lock = proc::lock(&ctx.home.backup_lock(), "backup")?;
    with_postgres(ctx, reporter, || {
        let mut real = RealOps::new(ctx, reporter);
        real.new_release = to.clone();
        let mut ops = Replace {
            real,
            dir,
            to,
            from: None,
            loaded: None,
            settings,
            saved: None,
            swapped: false,
            files: Vec::new(),
            data: Vec::new(),
        };
        replace_with(&mut ops)?;
        Ok(ops.saved)
    })
}

/// Runs `work` with PostgreSQL up, and stops it again if Mint as a whole is stopped.
fn with_postgres<T>(ctx: &Ctx, reporter: &Reporter, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let stopped = ctx.pid(Svc::Postgres).is_none();
    ctx.start(Svc::Postgres, reporter)?;
    let result = work();
    if stopped && !services::desired_up(&ctx.home) {
        ctx.stop(Svc::Postgres, reporter)?;
    }
    result
}

/// The copy's settings as this computer can use them, or none when nothing would change. Ports and
/// programs belong to the computer, and so does a music folder that isn't here.
pub fn settings_in(dir: &Path, here: &Settings) -> Result<Option<Settings>> {
    let file = dir.join("mint.toml");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    let mut settings =
        Settings::parse(&text).with_context(|| format!("{} can't be used", file.display()))?;
    settings.ports = here.ports.clone();
    settings.tools = here.tools.clone();
    if !Path::new(settings.music.library_dir.trim()).is_dir() {
        settings.music = here.music.clone();
    }
    settings.validate()?;
    Ok((settings != *here).then_some(settings))
}

/// The current mint.env with the saved keys, and any saved extra this machine doesn't have.
fn merge_env(current: &str, saved: &str) -> Result<String> {
    let here = Secrets::parse(current)?;
    let saved = Secrets::parse(saved).context("the copy's mint.env can't be read")?;
    let mut text = String::new();
    let take = |key: &str| match key {
        "POSTGRES_PASSWORD" | "REDIS_PASSWORD" => false,
        "MINT_SIGNING_SECRET" | "ENCRYPTION_KEY" => !saved.get(key).is_empty(),
        _ => !here.values.contains_key(key),
    };
    for line in current.lines() {
        let key = line.trim().trim_start_matches("export ").split('=').next();
        let key = key.unwrap_or("").trim();
        if !(saved.values.contains_key(key) && take(key)) {
            text.push_str(line);
            text.push('\n');
        }
    }
    for (key, value) in saved.values.iter().filter(|(key, _)| take(key)) {
        text.push_str(&format!("{key}={value}\n"));
    }
    Ok(text)
}

// ----- commands -------------------------------------------------------------------

/// `mint backup`.
pub fn backup_now(home: &Home, reporter: &Reporter) -> Result<PathBuf> {
    let ctx = Ctx::load(home)?;
    // Only starting PostgreSQL for this needs the operations lock.
    let _lock = match ctx.pid(Svc::Postgres) {
        Some(_) => None,
        None => Some(proc::lock(&home.run_lock(), "backup")?),
    };
    with_postgres(&ctx, reporter, || run(&ctx, reporter))
}

/// Everything that can be restored, newest first.
pub fn choices(ctx: &Ctx) -> Vec<(u64, PathBuf)> {
    let mut all = copies(&ctx.home.nightly());
    all.extend(copies(&ctx.home.backups()));
    let second = ctx.settings.backups.copy_to.trim();
    if !second.is_empty() {
        all.extend(copies(Path::new(second)));
    }
    all.sort();
    all.reverse();
    all
}

/// The copy someone named: its own folder, or the newest one in a folder of copies.
pub fn find(path: &Path) -> Result<PathBuf> {
    let path =
        std::fs::canonicalize(path).with_context(|| format!("{} is not there", path.display()))?;
    if path.join("mint.dump").is_file() {
        return Ok(path);
    }
    copies(&path)
        .into_iter()
        .next()
        .map(|(_, dir)| dir)
        .with_context(|| format!("there is no Mint backup in {}", path.display()))
}

/// `mint restore`, once the copy is chosen and confirmed.
pub fn restore(
    home: &Home,
    dir: &Path,
    settings: Option<Settings>,
    reporter: &Reporter,
) -> Result<Option<PathBuf>> {
    let ctx = Ctx::load(home)?;
    let saved = {
        let _lock = proc::lock(&home.run_lock(), "restore")?;
        replace(&ctx, Some(dir), settings, None, reporter)?
    };
    // What the backup had counts, not what a new Mint begins with.
    crate::starter::decline(home)?;
    // Mint is back up by now; songs play as they arrive.
    let beside = dir.parent().map(|parent| parent.join(MUSIC));
    let second = PathBuf::from(ctx.settings.backups.copy_to.trim()).join(MUSIC);
    if let Some(music) = beside
        .into_iter()
        .chain([second])
        .find(|path| path.is_absolute() && path.is_dir())
    {
        reporter.step(format!("Copying missing songs from {}", music.display()));
        match add_music(&music, &home.acquired()) {
            Ok(added) => reporter.line(format!("  Songs copied back: {added}")),
            Err(error) => reporter.line(format!(
                "Some songs could not be copied back from {}: {error:#}",
                music.display()
            )),
        }
    }
    Ok(saved)
}

/// Starts the nightly copy on its own thread when it is time, so the supervisor keeps watching.
pub fn nightly(ctx: &Ctx, quiet: bool, reporter: &Reporter) -> Option<std::thread::JoinHandle<()>> {
    if !Status::load(&ctx.home).due(now(), quiet) || !ctx.ready(Svc::Postgres) {
        return None;
    }
    let (ctx, reporter) = (ctx.clone(), reporter.clone());
    Some(std::thread::spawn(move || {
        match run(&ctx, &reporter) {
            Ok(dir) => reporter.line(format!("nightly backup saved to {}", dir.display())),
            Err(error) => reporter.line(format!("nightly backup failed: {error:#}")),
        }
        // A try that couldn't even begin leaves no mark; don't repeat it every few seconds.
        std::thread::sleep(Duration::from_secs(60));
    }))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::builder;

    struct Scratch(Home);
    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("mint-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let home = Home { root };
            home.ensure_layout().unwrap();
            Self(home)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.root);
        }
    }

    #[test]
    fn due_once_a_night_and_soon_after_a_missed_one() {
        let now = 1_000 * HOUR;
        let status = |tried: u64, saved: Option<u64>| Status {
            tried: Some(now - tried * HOUR),
            saved: saved.map(|hours| now - hours * HOUR),
            ..Status::default()
        };
        assert!(Status::default().due(now, false));
        assert!(status(24, Some(24)).due(now, true));
        assert!(!status(24, Some(24)).due(now, false));
        assert!(!status(19, Some(19)).due(now, true));
        assert!(status(37, Some(37)).due(now, false));
        assert!(!status(0, None).due(now, true), "waits after a failure");
        assert!(status(1, Some(40)).due(now, false));
    }

    #[test]
    fn keys_come_from_the_copy_and_passwords_stay() {
        let merged = merge_env(
            "# mine\nPOSTGRES_PASSWORD=here\nREDIS_PASSWORD=here\nexport ENCRYPTION_KEY=\"new\"\nMINT_SIGNING_SECRET=new\nMINT_MODELS_DIR=/here\n",
            "POSTGRES_PASSWORD=old\nREDIS_PASSWORD=old\nENCRYPTION_KEY=a+b/c=\nMINT_SIGNING_SECRET=old\nMINT_MODELS_DIR=/old\nSPOTIFY_CLIENT_ID=id\n",
        )
        .unwrap();
        assert!(merged.starts_with("# mine\n"));
        let values = Secrets::parse(&merged).unwrap();
        for (key, value) in [
            ("POSTGRES_PASSWORD", "here"),
            ("REDIS_PASSWORD", "here"),
            ("ENCRYPTION_KEY", "a+b/c="),
            ("MINT_SIGNING_SECRET", "old"),
            ("MINT_MODELS_DIR", "/here"),
            ("SPOTIFY_CLIENT_ID", "id"),
        ] {
            assert_eq!(values.get(key), value, "{key}");
        }
    }

    #[test]
    fn settings_from_another_computer_fit_this_one() {
        let scratch = Scratch::new("settings");
        let dir = &scratch.0.root;
        let here = Settings::default();
        assert_eq!(settings_in(dir, &here).unwrap(), None);
        let mut old = Settings::default();
        old.server.domain = "music.example.com".into();
        old.ports.postgres = 5000;
        old.tools.node_bin = "/old/node".into();
        old.music.library_dir = "/not/here".into();
        let write = |text: &str| std::fs::write(dir.join("mint.toml"), text).unwrap();
        write(&old.render().unwrap());
        let mut fitted = here.clone();
        fitted.server.domain = "music.example.com".into();
        assert_eq!(settings_in(dir, &here).unwrap(), Some(fitted.clone()));
        assert_eq!(settings_in(dir, &fitted).unwrap(), None, "nothing left to change");
        old.music.library_dir = dir.display().to_string();
        write(&old.render().unwrap());
        fitted.music = old.music.clone();
        assert_eq!(settings_in(dir, &here).unwrap(), Some(fitted));
        write("[newer]\nthing = 1\n");
        assert!(settings_in(dir, &here).is_err());
    }

    #[test]
    fn pruning_keeps_the_newest_the_protected_and_everything_else() {
        let scratch = Scratch::new("prune");
        let dir = scratch.0.backups();
        for name in [
            "1700000001-aaa",
            "1700000002-bbb",
            "1700000003-ccc",
            "1700000004-ddd",
            "1700000005-eee.partial",
            "holiday-photos",
            "2024-trip",
            "photos.partial",
        ] {
            std::fs::create_dir(dir.join(name)).unwrap();
        }
        prune(&dir, 2, &[dir.join("1700000001-aaa")]);
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "1700000001-aaa",
                "1700000004-ddd",
                "2024-trip",
                "holiday-photos",
                "photos.partial"
            ]
        );
        assert_eq!(latest(&dir, "ddd"), Some(dir.join("1700000004-ddd")));
        assert_eq!(latest(&dir, "dd"), None);
    }

    #[test]
    fn the_second_folder_gets_songs_but_is_never_created() {
        let scratch = Scratch::new("copy");
        let drive = scratch.0.root.with_extension("drive");
        let _ = std::fs::remove_dir_all(&drive);
        let mut settings = Settings::default();
        settings.backups.copy_to = drive.display().to_string();
        settings.save(&scratch.0).unwrap();
        let ctx = Ctx::load(&scratch.0).unwrap();
        let backup = scratch.0.nightly().join("1700000001-aaa");
        std::fs::create_dir(&backup).unwrap();
        std::fs::write(backup.join("mint.dump"), "dump").unwrap();
        let acquired = scratch.0.acquired();
        std::fs::create_dir_all(acquired.join("sub")).unwrap();
        for name in ["one.opus", "sub/two.m4a", "video.mp4", "half.opus.partial"] {
            std::fs::write(acquired.join(name), name).unwrap();
        }

        let error = copy_out(&ctx, &backup, &Reporter::Quiet).unwrap_err();
        assert!(
            error.to_string().contains("is the drive connected"),
            "{error}"
        );
        assert!(!drive.exists());

        std::fs::create_dir(&drive).unwrap();
        copy_out(&ctx, &backup, &Reporter::Quiet).unwrap();
        assert!(drive.join("1700000001-aaa/mint.dump").is_file());
        assert!(
            drive.join("music/one.opus").is_file() && drive.join("music/sub/two.m4a").is_file()
        );
        assert!(!drive.join("music/video.mp4").exists());

        // A song lost here stays in the copy and comes back from it.
        std::fs::remove_file(acquired.join("one.opus")).unwrap();
        assert_eq!(add_music(&acquired, &drive.join("music")).unwrap(), 0);
        assert_eq!(add_music(&drive.join("music"), &acquired).unwrap(), 1);
        assert_eq!(
            find(&drive).unwrap(),
            std::fs::canonicalize(&drive)
                .unwrap()
                .join("1700000001-aaa")
        );
        std::fs::remove_dir_all(&drive).unwrap();
    }

    #[test]
    fn the_data_of_a_feature_is_packed_whole_or_not_at_all() {
        let scratch = Scratch::new("data");
        let dir = scratch.0.plugin_data().join("garden");
        std::fs::create_dir_all(dir.join("members/deep")).unwrap();
        std::fs::write(dir.join("members/ada.json"), "ada").unwrap();
        std::fs::write(dir.join("members/deep/x"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", dir.join("link")).unwrap();
        std::fs::create_dir_all(scratch.0.plugin_data().join(".before-5-garden")).unwrap();
        assert_eq!(plugin_data(&scratch.0), [("garden".to_owned(), dir.clone())]);
        let (file, to) = (scratch.0.join("data.zip"), scratch.0.join("to"));
        let names = || {
            let zip = zip::ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
            zip.file_names().map(str::to_owned).collect::<Vec<_>>()
        };
        pack_data(&dir, &file, 4).unwrap();
        assert_eq!(names(), ["members/ada.json", "members/deep/x"]);
        unpack_data(&file, &to).unwrap();
        assert_eq!(std::fs::read(to.join("members/ada.json")).unwrap(), b"ada");
        assert!(pack_data(&dir, &file, 3).unwrap_err().to_string().contains("are saved"));
        // Finished copies count instead of what the plugin works on, and go back to where they belong.
        std::fs::create_dir(dir.join("backup")).unwrap();
        std::fs::write(dir.join("backup/garden.db"), "db").unwrap();
        pack_data(&dir, &file, 3).unwrap();
        assert_eq!(names(), ["garden.db"]);

        for (name, link) in [("../evil", false), ("/evil", false), ("a/../../evil", false), ("evil", true)] {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            match link {
                true => zip.add_symlink(name, "/etc/passwd", options).unwrap(),
                false => zip.start_file(name, options).unwrap(),
            }
            zip.finish().unwrap();
            let to = scratch.0.join("deep/to");
            let _ = std::fs::remove_dir_all(&to);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            assert!(unpack_data(&file, &to).unwrap_err().to_string().contains("leads outside"), "{name}");
            assert!(!scratch.0.join("deep/evil").exists() && !scratch.0.join("evil").exists() && !Path::new("/evil").exists());
        }
    }

    #[derive(Default)]
    struct Fake {
        log: Vec<&'static str>,
        fail: Vec<&'static str>,
    }
    impl Fake {
        fn step(&mut self, name: &'static str) -> Result<()> {
            self.log.push(name);
            // Each failure happens once, as a broken change is undone before the next start.
            match self.fail.iter().position(|f| *f == name) {
                Some(at) => bail!("{} failed", self.fail.remove(at)),
                None => Ok(()),
            }
        }
    }
    impl ReplaceOps for Fake {
        fn prepare(&mut self) -> Result<()> {
            self.step("prepare")
        }
        fn stop(&mut self) -> Result<()> {
            self.step("stop")
        }
        fn save_today(&mut self) -> Result<()> {
            self.step("save")
        }
        fn change(&mut self) -> Result<()> {
            self.step("change")
        }
        fn undo(&mut self) -> Result<()> {
            self.step("undo")
        }
        fn start(&mut self) -> Result<()> {
            self.step("start")
        }
        fn finish(&mut self) {
            let _ = self.step("finish");
        }
    }

    #[test]
    fn today_is_saved_before_any_change_and_every_failure_puts_it_back() {
        for (fail, ok, log) in [
            (
                vec![],
                true,
                vec!["prepare", "stop", "save", "change", "start", "finish"],
            ),
            (vec!["prepare"], false, vec!["prepare"]),
            (
                vec!["stop"],
                false,
                vec!["prepare", "stop", "undo", "start"],
            ),
            (
                vec!["save"],
                false,
                vec!["prepare", "stop", "save", "undo", "start"],
            ),
            (
                vec!["change"],
                false,
                vec!["prepare", "stop", "save", "change", "stop", "undo", "start"],
            ),
            (
                vec!["start"],
                false,
                vec![
                    "prepare", "stop", "save", "change", "start", "stop", "undo", "start",
                ],
            ),
        ] {
            let mut fake = Fake {
                fail: fail.clone(),
                ..Fake::default()
            };
            assert_eq!(replace_with(&mut fake).is_ok(), ok, "{fail:?}");
            assert_eq!(fake.log, log, "{fail:?}");
        }
    }

    /// A throwaway PostgreSQL in a scratch Mint home, stopped again whatever happens.
    pub struct Server(pub Ctx, #[allow(dead_code)] Scratch);
    impl Server {
        pub fn start(name: &str) -> Self {
            let scratch = Scratch::new(name);
            let listeners: Vec<_> = (0..8)
                .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
                .collect();
            let port = |i: usize| listeners[i].local_addr().unwrap().port();
            let mut settings = Settings::default();
            settings.server.port = port(0);
            let ports = &mut settings.ports;
            (ports.postgres, ports.redis, ports.media) = (port(1), port(2), port(3));
            (ports.api, ports.realtime, ports.catalog) = (port(4), port(5), port(6));
            ports.cloudflared_metrics = port(7);
            settings.save(&scratch.0).unwrap();
            drop(listeners);
            // A process that another test is starting right now may hold them a moment longer.
            while proc::port_open(settings.ports.postgres) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let server = Self(Ctx::load(&scratch.0).unwrap(), scratch);
            server.0.start(Svc::Postgres, &Reporter::Quiet).unwrap();
            for db in DATABASES {
                server.0.psql(db, "CREATE TABLE likes(song text)").unwrap();
            }
            server
        }
        fn like(&self, song: &str) {
            for db in DATABASES {
                let sql = format!("INSERT INTO likes VALUES ('{song}')");
                self.0.psql(db, &sql).unwrap();
            }
        }
        fn likes(&self) -> String {
            let all = DATABASES.map(|db| {
                self.0
                    .psql(db, "SELECT string_agg(song, ',' ORDER BY song) FROM likes")
                    .unwrap()
            });
            assert_eq!(all[0], all[1]);
            all[0].clone()
        }
        fn databases(&self) -> String {
            let sql = "SELECT string_agg(datname, ',' ORDER BY datname) FROM pg_database WHERE datname LIKE 'mint%'";
            self.0.psql("postgres", sql).unwrap()
        }
        fn release(&self, sha: &str) -> PathBuf {
            let dir = self.0.home.releases().join(sha);
            std::fs::create_dir_all(&dir).unwrap();
            let info = builder::ReleaseInfo {
                sha: sha.into(),
                ..Default::default()
            };
            std::fs::write(dir.join("release.json"), serde_json::to_vec(&info).unwrap()).unwrap();
            dir
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            // A restore that starts Mint leaves Redis and more running, not only PostgreSQL.
            let _ = self.0.stop_all(&Reporter::Quiet);
        }
    }

    #[test]
    fn real_databases_survive_restores_damage_and_rollbacks() {
        let server = Server::start("restore");
        let (ctx, quiet) = (&server.0, &Reporter::Quiet);
        let home = &ctx.home;
        server.like("a");
        std::fs::write(home.admin_password_file(), "first").unwrap();
        // A plugin's sign-in travels with the copy.
        let with_plugin = server.release("accountsaccounts");
        crate::plugins::tests::write(&with_plugin.join("plugins"), "demo", "");
        paths::switch_symlink(&home.current(), &with_plugin).unwrap();
        let signed_in = home.join("config/demo-account");
        std::fs::write(&signed_in, "mine").unwrap();
        // And what a feature keeps, also in the copy on another drive.
        let garden = home.plugin_data().join("garden");
        std::fs::create_dir_all(garden.join("members")).unwrap();
        std::fs::write(garden.join("members/ada.json"), "twelve plants").unwrap();
        std::fs::create_dir_all(home.plugin_data().join("huge")).unwrap();
        std::fs::File::create(home.plugin_data().join("huge/film")).unwrap().set_len(DATA_LIMIT + 1).unwrap();
        let drive = home.root.with_extension("drive");
        std::fs::create_dir_all(&drive).unwrap();
        let mut copying = ctx.clone();
        copying.settings.backups.copy_to = drive.display().to_string();
        let backup = run(&copying, quiet).unwrap();
        let there = drive.join(backup.file_name().unwrap());
        assert_eq!(std::fs::read(there.join("plugin-data.garden.zip")).unwrap(), std::fs::read(backup.join("plugin-data.garden.zip")).unwrap());
        assert_eq!(Status::load(home).left_out.as_deref(), Some("data of plugins (huge)"));
        assert!(Status::load(home).copy_error.is_none() && Status::load(home).summary(now()).ends_with("left out: data of plugins (huge)"));
        std::fs::remove_dir_all(&drive).unwrap();
        assert!(backup.join("plugin-data.huge.left-out").is_file());
        std::fs::write(garden.join("members/ada.json"), "thirteen").unwrap();
        std::fs::write(garden.join("members/grace.json"), "new here").unwrap();
        assert_eq!(made_at(&backup), Status::load(home).saved);
        assert!(backup.join("mint.env").is_file());
        std::fs::remove_file(&signed_in).unwrap();

        // Restoring brings the old data and keys back, and saves what was there.
        server.like("b");
        std::fs::write(home.admin_password_file(), "second").unwrap();
        // One that came after the copy, and one that is too large to be saved today.
        let (late, film) = (home.plugin_data().join("late"), home.plugin_data().join("huge/film"));
        std::fs::create_dir_all(&late).unwrap();
        std::fs::write(late.join("bob"), "joined later").unwrap();
        std::fs::File::create(garden.join("members/film")).unwrap().set_len(DATA_LIMIT + 1).unwrap();
        let today = restore(home, &backup, None, quiet).unwrap().unwrap();
        assert_eq!(server.likes(), "a");
        assert_eq!(std::fs::read(home.admin_password_file()).unwrap(), b"first");
        assert_eq!(server.databases(), "mint,mint_catalog");
        assert_eq!(std::fs::read(&signed_in).unwrap(), b"mine");
        assert_eq!(std::fs::read(garden.join("members/ada.json")).unwrap(), b"twelve plants");
        assert!(!garden.join("members/grace.json").exists(), "she wasn't a member then");
        assert!(!late.exists(), "nobody in the copy knows this data");
        assert!(film.exists(), "the copy was made without it, so it stays");
        let beside = || {
            let names = std::fs::read_dir(home.plugin_data()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
            names.filter(|name| name.starts_with('.')).collect::<Vec<_>>()
        };
        // What today's copy has is gone; what it doesn't have is kept and never deleted.
        let [kept] = &beside()[..] else { panic!("{:?}", beside()) };
        assert!(kept.starts_with(".before-") && kept.ends_with("-garden"), "{kept}");
        let kept = home.plugin_data().join(kept);
        assert_eq!(std::fs::read(kept.join("members/grace.json")).unwrap(), b"new here");
        assert!(today.join("plugin-data.late.zip").is_file() && !today.join("plugin-data.garden.zip").exists());
        // As somebody would who wants it back.
        std::fs::remove_file(kept.join("members/film")).unwrap();
        pack_data(&kept, &today.join("plugin-data.garden.zip"), DATA_LIMIT).unwrap();
        std::fs::remove_dir_all(&kept).unwrap();
        std::fs::remove_dir_all(home.plugin_data().join("huge")).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&signed_in).unwrap().permissions()) & 0o777, 0o600);
        // Never over a sign-in that is there.
        std::fs::write(&signed_in, "newer").unwrap();
        replace(ctx, Some(&today), None, None, quiet).unwrap();
        assert_eq!(server.likes(), "a,b");
        assert_eq!(std::fs::read(&signed_in).unwrap(), b"newer");
        assert_eq!(std::fs::read(garden.join("members/ada.json")).unwrap(), b"thirteen");
        assert_eq!((std::fs::read(late.join("bob")).unwrap(), beside()), (b"joined later".to_vec(), Vec::new()));
        assert_eq!(
            std::fs::read(home.admin_password_file()).unwrap(),
            b"second"
        );

        // A copy cut short still lists its contents, so only loading it finds out.
        let dump = backup.join("mint_catalog.dump");
        let whole = std::fs::read(&dump).unwrap();
        std::fs::write(&dump, &whole[..whole.len() - 40]).unwrap();
        assert!(replace(ctx, Some(&backup), None, None, quiet).is_err());
        std::fs::write(&dump, "rubbish").unwrap();
        assert!(replace(ctx, Some(&backup), None, None, quiet).is_err());
        assert_eq!(server.likes(), "a,b");
        assert_eq!(server.databases(), "mint,mint_catalog");
        std::fs::write(&dump, whole).unwrap();

        // Going back a release and forward again loses nothing on either side.
        let (old, new) = (
            server.release("oldoldoldold"),
            server.release("newnewnewnew"),
        );
        paths::switch_symlink(&home.previous(), &old).unwrap();
        paths::switch_symlink(&home.current(), &old).unwrap();
        save(ctx, &home.backups(), &label(home), quiet).unwrap();
        paths::switch_symlink(&home.current(), &new).unwrap();
        server.like("c");
        let plan = update::Rollback::plan(home).unwrap();
        assert!(plan.copy.is_some() && plan.question(now()).contains("ago"));
        let left = update::current_info(home).unwrap().sha;
        update::rollback(ctx, &plan, quiet).unwrap();
        assert_eq!(update::failed_target(home), Some(left), "not installed again by itself");
        assert_eq!(home.current_release(), std::fs::canonicalize(&old).ok());
        assert_eq!(server.likes(), "a,b");
        assert!(
            update::rollback(ctx, &plan, quiet).is_err(),
            "a stale plan is refused"
        );
        update::rollback(ctx, &update::Rollback::plan(home).unwrap(), quiet).unwrap();
        assert_eq!(home.current_release(), std::fs::canonicalize(&new).ok());
        assert_eq!(server.likes(), "a,b,c");

        // A copy from a Mint folder elsewhere finds its songs here.
        let sql = "CREATE TABLE tracks(file_path text, existing_file_path text);
            CREATE TABLE music_videos(track_id int, state text, file_path text);
            INSERT INTO tracks VALUES ('/old/home/data/music/acquired/one.opus', '/nas/two.flac');
            INSERT INTO music_videos VALUES (1, 'ready', '/old/home/data/music/acquired/one.mp4'), (2, 'none', NULL)";
        ctx.psql("mint", sql).unwrap();
        let moved = run(ctx, quiet).unwrap();
        replace(ctx, Some(&moved), None, None, quiet).unwrap();
        assert_eq!(
            ctx.psql("mint", "SELECT * FROM tracks").unwrap(),
            format!("{}/one.opus|/nas/two.flac", home.acquired().display())
        );
        assert_eq!(
            ctx.psql("mint", "SELECT * FROM music_videos ORDER BY 1")
                .unwrap(),
            "1|available|\n2|none|"
        );

        // On a new computer the settings come along.
        let mut theirs = ctx.settings.clone();
        theirs.features.music_videos = true;
        std::fs::write(moved.join("cloudflared-token"), "theirs").unwrap();
        std::fs::write(home.tunnel_token_file(), "ours").unwrap();
        let token = || std::fs::read_to_string(home.tunnel_token_file()).unwrap();
        replace(ctx, Some(&moved), Some(theirs.clone()), None, quiet).unwrap();
        assert_eq!(Settings::load(home).unwrap(), Some(theirs.clone()));
        assert_eq!(token(), "ours", "the same tunnel keeps its token");
        theirs.tunnel.hostname = "old.example.com".into();
        replace(ctx, Some(&moved), Some(theirs.clone()), None, quiet).unwrap();
        assert_eq!(token(), "theirs");

        // If Mint can't start on the restored data, all of it comes back.
        let mut broken = theirs.clone();
        (broken.tunnel.enabled, broken.tunnel.hostname) = (true, "music.example.com".into());
        services::set_desired(home, true).unwrap();
        let error = replace(ctx, Some(&backup), Some(broken), None, quiet).unwrap_err();
        assert_eq!(std::fs::read(garden.join("members/ada.json")).unwrap(), b"thirteen");
        assert_eq!((std::fs::read(late.join("bob")).unwrap(), beside()), (b"joined later".to_vec(), Vec::new()));
        assert_eq!(Settings::load(home).unwrap(), Some(theirs));
        assert!(
            format!("{error:#}").contains("put back as it was"),
            "{error:#}"
        );
        assert_eq!(server.likes(), "a,b,c");
        assert_eq!(
            std::fs::read(home.admin_password_file()).unwrap(),
            b"second"
        );
        assert_eq!(server.databases(), "mint,mint_catalog");
    }
}
