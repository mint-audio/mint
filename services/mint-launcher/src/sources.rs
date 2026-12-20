//! Places plugins come from: any https address, or a folder on this computer, that holds plain files.
//! `services/source-rs` reads them; this is where Mint keeps what it knows about them, and how it
//! downloads.

use std::io::Write;
use std::ops::Deref;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, ensure, Context, Result};

use crate::paths::Home;
use crate::proc;

pub use mint_sources::{
    copy_up_to, fingerprint, newer, open, platform, shows_well, version_numbers, Added, Address, Answer, List, Package, Plugin, Source,
    Version, FORMAT, LIST, SIGNATURE,
};

/// Where the free music plugin of this project is, and the key that signs it. Every Mint knows this
/// source without adding it. Nothing is asked of it until somebody looks or has a plugin from it.
const FREE_MUSIC: (&str, &str) = ("https://mint-audio.github.io/mint-plugin-free-music/", "W8ZveQe6hGYPInzV6A70yYozdtAjsBaGUmOoPqYEbag=");
/// Where the plugins are that this project makes itself, once that place is public. Nobody has it without adding it, but
/// parts of Mint that became plugins are fetched from here and from nowhere else (`moved.rs`).
const OFFICIAL: Option<(&str, &str)> = Some(("https://mint-audio.github.io/mint-plugins/", "qDJBuSfn+Mj0vXgrqDcsydJMvpN1yfrG+Tksx9xLdYk="));
/// Puts another one in its place, as `ADDRESS KEY`.
#[cfg(not(test))]
const OFFICIAL_INSTEAD: &str = "MINT_OFFICIAL_SOURCE";
/// Puts another source in its place, as `ADDRESS KEY`, or none with `off`. For trials.
#[cfg(not(test))]
const INSTEAD: &str = "MINT_FREE_MUSIC_SOURCE";
/// What people type before `source` and `plugins`.
const COMMAND: &str = "mint";

/// Downloads with the curl of this computer, if there is one.
pub struct Curl<'a>(pub Option<&'a Path>);

impl mint_sources::Fetch for Curl<'_> {
    fn get(&self, url: &str, limit: u64, seconds: u32, to: &mut dyn Write) -> Result<()> {
        download(self.0.context("curl not found (mint doctor)")?, url, limit, seconds, to)
    }
}

/// Other users of this computer can read the arguments of a program, so curl gets the address on its
/// standard input. What it says about a failure is not passed on either.
fn download(curl: &Path, url: &str, limit: u64, seconds: u32, to: &mut dyn Write) -> Result<()> {
    let mut cmd = Command::new(curl);
    cmd.args(["-q", "--config", "-"]);
    let protocol = match url.starts_with("https://") {
        true => "proto = \"=https\"\nproto-redir = \"=https\"\ntlsv1.2\nlocation\nmax-redirs = 5\n",
        false => "proto = \"=http\"\nnoproxy = \"*\"\n",
    };
    let config = format!(
        "url = \"{url}\"\n{protocol}globoff\nsilent\nfail\nconnect-timeout = 10\nspeed-limit = 10000\nspeed-time = 30\nmax-time = {seconds}\nmax-filesize = {limit}\nwrite-out = \"%{{stderr}}%{{http_code}}\"\n"
    );
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("cannot run curl")?;
    child.stdin.take().unwrap().write_all(config.as_bytes())?;
    let copied = copy_up_to(child.stdout.take().unwrap(), limit, to);
    if copied.is_err() {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    copied?;
    if output.status.success() {
        return Ok(());
    }
    let answer = String::from_utf8_lossy(&output.stderr).trim().to_string();
    bail!(match output.status.code() {
        Some(22) if answer == "401" || answer == "403" => format!("the server there refused ({answer}); the address may need another name and password"),
        Some(22) if answer == "404" => "the server there has no such file (404)".into(),
        Some(22) => format!("the server there answered with an error ({answer})"),
        Some(1) => "it leads to an address that isn't https".into(),
        Some(5 | 6) => "no server with this name was found".into(),
        Some(7) => "no server answers there".into(),
        Some(28) => "the server there took too long".into(),
        Some(35 | 51 | 53..=60 | 66 | 77 | 80 | 83 | 90 | 91) => "no safe connection could be made; its certificate may have expired".into(),
        Some(47) => "it leads from one address to the next without end".into(),
        Some(63) => "a file there is larger than it may be".into(),
        code => format!("it can't be reached (curl {})", code.map_or("was stopped".into(), |code| code.to_string())),
    })
}

/// The source nobody has to add.
pub fn built_in() -> Option<Source> {
    #[cfg(test)]
    let instead = tests::BUILT_IN.with_borrow(|set| Some(set.clone().unwrap_or("off".into())));
    #[cfg(not(test))]
    let instead = std::env::var(INSTEAD).ok().filter(|text| !text.trim().is_empty());
    let (address, key) = match instead.as_deref().map(str::trim) {
        None => FREE_MUSIC,
        Some(text) => text.rsplit_once(' ')?,
    };
    Some(Source::built_in(address.trim(), key, crate::starter::NAME))
}

/// This project's own source, added if it isn't yet. For whoever holds the operations lock.
pub fn official(home: &Home, curl: Option<&Path>) -> Result<Source> {
    #[cfg(test)]
    let instead = tests::OFFICIAL_ONE.with_borrow(Clone::clone);
    #[cfg(not(test))]
    let instead = std::env::var(OFFICIAL_INSTEAD).ok().filter(|text| !text.trim().is_empty());
    let given = instead.as_deref().map(str::trim).and_then(|text| text.rsplit_once(' '))
        // Tests never ask the real one.
        .or(OFFICIAL.filter(|_| !cfg!(test)));
    let (address, key) = given.context("this Mint doesn't know yet where this project's plugins are")?;
    if let Some(source) = load(home)?.into_iter().find(|source| source.key == key) {
        return Ok(source);
    }
    let look = store(home).look(address.trim(), &Curl(curl))?;
    ensure!(look.list.key == key, "what is at {address} isn't signed by this project");
    store(home).add(look)?;
    load(home)?.into_iter().find(|source| source.key == key).context("it was added")
}

fn store(home: &Home) -> mint_sources::Store {
    mint_sources::Store { file: home.plugin_sources(), lists: home.source_lists(), built_in: built_in(), command: COMMAND }
}

pub fn load(home: &Home) -> Result<Vec<Source>> {
    store(home).load()
}

/// The sources here and those of a backup, to put into the file.
pub fn with_those_of(home: &Home, backup: &[u8]) -> Result<Vec<u8>> {
    store(home).with_those_of(backup)
}

/// What a source offered when it was last asked.
pub fn last(home: &Home, source: &Source) -> Option<List> {
    store(home).last(source)
}

/// Asks sources for their lists.
pub fn ask(sources: Vec<Source>, curl: Option<&Path>) -> Vec<Answer> {
    mint_sources::ask(sources, &Curl(curl))
}

/// Remembers the answers. For whoever holds the operations lock.
pub fn note(home: &Home, answers: &[Answer]) -> Result<()> {
    store(home).note(answers)
}

/// [`ask`] every source, for a command, which doesn't hold the lock: what it learned is noted unless something else
/// is going on.
pub fn ask_now(home: &Home) -> Result<Vec<Answer>> {
    let answers = ask(load(home)?, crate::deps::which_native("curl").as_deref());
    if let Ok(Some(_lock)) = proc::try_lock(&home.run_lock()) {
        note(home, &answers)?;
    }
    Ok(answers)
}

/// A source somebody is looking at, not yet agreed to.
pub struct Offer(mint_sources::Look);

impl Deref for Offer {
    type Target = mint_sources::Look;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Offer {
    pub fn look(home: &Home, address: &str, curl: Option<&Path>) -> Result<Self> {
        store(home).look(address, &Curl(curl)).map(Self)
    }

    /// Adds it, or gives the source with this key its new address.
    pub fn add(self, home: &Home) -> Result<Added> {
        let _lock = proc::lock(&home.run_lock(), "plugin source")?;
        store(home).add(self.0)
    }
}

/// Forgets a source. Plugins from it stay, without updates.
pub fn remove(home: &Home, which: &str) -> Result<Source> {
    let _lock = proc::lock(&home.run_lock(), "plugin source")?;
    store(home).remove(which)
}

/// What can be installed under this id; see [`mint_sources::find`].
pub fn find(answers: &[Answer], id: &str, from: Option<&str>, version: Option<&str>) -> Result<mint_sources::Offer> {
    mint_sources::find(answers, id, from, version, COMMAND)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    thread_local! {
        /// `ADDRESS KEY` of what passes for this project's source.
        pub static OFFICIAL_ONE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
        /// What [`built_in`] knows in a test. Never the real one, which is on the internet.
        pub static BUILT_IN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }

    #[test]
    fn the_built_in_source_makes_sense() {
        assert!(matches!(Address::parse(FREE_MUSIC.0).unwrap(), Address::Web(url) if url == FREE_MUSIC.0));
        mint_sources::key_from(FREE_MUSIC.1).unwrap();
        assert!(built_in().is_none() && mint_sources::plain(crate::starter::ID));
    }

    /// What somebody sees who looks at this address.
    pub fn offer(address: &str, list: serde_json::Value) -> Offer {
        Offer(mint_sources::Look::pretend(Address::parse(address).unwrap(), serde_json::from_value(list).unwrap()))
    }
}
