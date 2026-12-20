//! What the supervisor tells the browser's Health page, and the one thing the page may ask of it.
//! Both are files in `run/`: the API reads `server-status.json` and creates `update-request`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::apps;
use crate::builder::now;
use crate::config::{AutoUpdate, Settings};
use crate::paths::{self, Home};
use crate::installs;
use crate::plugins;
use crate::update::{self, UpdateInfo};

const DAY: u64 = 24 * 3600;
const MAX_RESTARTS: usize = 99;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Health {
    /// When this was written. An old one means that no supervisor is running.
    pub at: u64,
    /// Parts that don't come back.
    pub down: BTreeSet<String>,
    /// When each part was restarted in the last day.
    pub restarts: BTreeMap<String, Vec<u64>>,
    pub updating: bool,
    /// Updates install by themselves in the quiet hour.
    pub automatic: bool,
    /// When the next quiet hour starts.
    pub tonight: u64,
    /// What a waiting update changes, newest first.
    pub update: Option<Vec<String>>,
    pub failed: Option<Failed>,
    pub sign_ins: Vec<String>,
    /// The apps Mint builds, when that is switched on.
    pub apps: Vec<apps::Status>,
    /// What plugins are called, as the parts above only have their ids.
    pub names: BTreeMap<String, String>,
    /// What there is to know about plugins from a source.
    pub plugins: Vec<installs::Note>,
    /// Plugins whose sign-in expired, with what they are called. Their ids are in `sign_ins` too.
    pub accounts: Vec<Account>,
    #[serde(skip)]
    asked: plugins::Asked,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Failed {
    pub at: u64,
    pub target: String,
}

impl Health {
    pub fn load(home: &Home) -> Self {
        let last: Self = std::fs::read_to_string(home.server_status())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            updating: false,
            down: BTreeSet::new(),
            ..last
        }
    }

    pub fn restarted(&mut self, part: &str) {
        let times = self.restarts.entry(part.into()).or_default();
        times.push(now());
        let extra = times.len().saturating_sub(MAX_RESTARTS);
        times.drain(..extra);
    }

    pub fn look(&mut self, home: &Home, settings: &Settings) {
        let now = now();
        self.restarts.retain(|_, times| {
            times.retain(|at| now.saturating_sub(*at) < DAY);
            !times.is_empty()
        });
        self.tonight = next_hour(now, settings.updates.quiet_hour);
        let info = update::load_state(home);
        self.sign_ins.clear();
        if info.as_ref().is_some_and(|info| info.auth_needed) {
            self.sign_ins.push("github".into());
        }
        self.names = installs::names(home);
        let expired = plugins::expired(home, &mut self.asked);
        self.accounts = expired
            .iter()
            .map(|id| Account { id: id.clone(), name: self.names.get(id).unwrap_or(id).clone() })
            .collect();
        self.sign_ins.extend(expired);
        self.plugins = installs::notes(home, settings.updates.auto_update);
        let target = info.as_ref().map(|info| info.target.clone());
        if self.note_update(settings.updates.auto_update, info) {
            withdraw(home);
        }
        // One that was rolled back waits until somebody asks for it.
        self.automatic &= target.is_none() || update::failed_target(home) != target;
    }

    /// True when there is nothing left to install, so a request for it is over too.
    fn note_update(&mut self, mode: AutoUpdate, info: Option<UpdateInfo>) -> bool {
        self.automatic = mode == AutoUpdate::Apply;
        if mode == AutoUpdate::Off {
            (self.update, self.failed) = (None, None);
            return true;
        }
        // A check that failed, say during an outage, says nothing new.
        let Some(info) = info.filter(|info| info.error.is_none()) else {
            return false;
        };
        if !info.available || self.failed.as_ref().is_some_and(|f| f.target != info.target) {
            self.failed = None;
        }
        let subject = |line: &String| line.split_once(' ').map_or("", |(_, s)| s).to_string();
        self.update = info
            .available
            .then(|| info.commits.iter().map(subject).collect());
        !info.available
    }

    /// Writes changes at once, and otherwise every minute to show that Mint is being watched.
    pub fn save(&mut self, home: &Home, written: &mut Self) {
        let now = now();
        self.at = written.at;
        if self == written && now.abs_diff(written.at) < 60 {
            return;
        }
        self.at = now;
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = paths::write_private(&home.server_status(), &text, 0o600);
        }
        *written = self.clone();
    }
}

/// Whether a supervisor is running.
pub fn watched(home: &Home) -> bool {
    now().saturating_sub(Health::load(home).at) < 150
}

pub fn requested(home: &Home) -> bool {
    home.update_request().exists()
}

pub fn withdraw(home: &Home) {
    let _ = std::fs::remove_file(home.update_request());
}

/// When the local clock next shows `hour`; now, while it does.
fn next_hour(now: u64, hour: u8) -> u64 {
    let hour = i32::from(hour);
    unsafe {
        let time = now as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&time, &mut tm);
        if tm.tm_hour == hour {
            return now;
        }
        if tm.tm_hour > hour {
            tm.tm_mday += 1;
        }
        (tm.tm_hour, tm.tm_min, tm.tm_sec, tm.tm_isdst) = (hour, 0, 0, -1);
        libc::mktime(&mut tm) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(target: &str, available: bool) -> UpdateInfo {
        UpdateInfo {
            target: target.into(),
            available,
            commits: vec!["abc1234 Add a thing".into()],
            ..Default::default()
        }
    }

    #[test]
    fn an_update_is_offered_until_it_is_installed() {
        let mut health = Health::default();
        assert!(!health.note_update(AutoUpdate::Notify, Some(info("a", true))));
        assert_eq!(health.update, Some(vec!["Add a thing".to_string()]));
        health.failed = Some(Failed {
            at: 1,
            target: "a".into(),
        });

        // An outage hides neither the update nor the request for it.
        let offline = UpdateInfo {
            error: Some("no network".into()),
            ..Default::default()
        };
        assert!(!health.note_update(AutoUpdate::Notify, Some(offline)));
        assert!(health.update.is_some() && health.failed.is_some());

        // A newer one may well work.
        assert!(!health.note_update(AutoUpdate::Apply, Some(info("b", true))));
        assert!(health.automatic && health.failed.is_none());

        assert!(health.note_update(AutoUpdate::Notify, Some(info("b", false))));
        assert_eq!(health.update, None);
    }

    #[test]
    fn the_file_is_written_when_something_changed_and_survives_a_new_supervisor() {
        let root = std::env::temp_dir().join(format!("mint-health-{}", std::process::id()));
        std::fs::create_dir_all(root.join("run")).unwrap();
        let home = Home { root: root.clone() };
        let (mut health, mut written) = (Health::default(), Health::default());
        health.updating = true;
        health.restarted("mintd");
        health.save(&home, &mut written);
        let next = Health::load(&home);
        assert!(!next.updating && next.at > 0);
        assert_eq!(next.restarts["mintd"].len(), 1);

        std::fs::remove_file(home.server_status()).unwrap();
        health.save(&home, &mut written);
        assert!(!home.server_status().exists(), "nothing new to say");
        health.down.insert("redis".into());
        health.save(&home, &mut written);
        assert!(home.server_status().exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_quiet_hour_is_ahead_or_now() {
        let now = 1_800_000_000;
        for hour in 0..24 {
            let at = next_hour(now, hour);
            assert!((now..now + DAY + 2 * 3600).contains(&at), "{hour}: {at}");
            assert_eq!(next_hour(at, hour), at);
        }
    }
}
