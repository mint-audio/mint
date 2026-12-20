//! How much of this computer's connection a volunteer gives, and when.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use chrono::{Local, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

const DAY: u64 = 24 * 60;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Limits {
    /// Fetched and sent together, until midnight.
    pub bytes_a_day: Option<u64>,
    pub bytes_a_second: Option<u64>,
    /// From and until, in minutes after midnight. It may run over midnight.
    pub hours: Option<(u64, u64)>,
}

/// `5 GB`, `800MB` or `1.5g`.
fn size(text: &str) -> Result<u64> {
    let text = text.trim().to_ascii_lowercase();
    let digits = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let unit = match text[digits..].trim().trim_end_matches("/s") {
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "g" | "gb" => 1e9,
        _ => bail!("say how much with KB, MB or GB, such as 5GB"),
    };
    let number: f64 = text[..digits].parse().ok().context("say how much with KB, MB or GB, such as 5GB")?;
    ensure!(number * unit >= 1e4, "that is too little to send a song with");
    Ok((number * unit) as u64)
}

fn minute(text: &str) -> Option<u64> {
    let (hour, minute) = text.trim().split_once(':').unwrap_or((text.trim(), "0"));
    let (hour, minute): (u64, u64) = (hour.parse().ok()?, minute.parse().ok()?);
    (minute < 60 && hour * 60 + minute <= DAY).then_some((hour * 60 + minute) % DAY)
}

fn hours(text: &str) -> Result<(u64, u64)> {
    let parse = || text.split_once('-').and_then(|(from, until)| Some((minute(from)?, minute(until)?)));
    let (from, until) = parse().context("write the hours like 22:00-07:00")?;
    ensure!(from != until, "these hours are all day; `--hours off` takes the limit away");
    Ok((from, until))
}

pub fn human_size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes / 1000),
        1_000_000..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

impl Limits {
    pub fn load(file: &Path) -> Self {
        std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    /// Changes one of them, as typed after `mint-worker limits`.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        let off = value.trim() == "off";
        match name {
            "--data" => self.bytes_a_day = (!off).then(|| size(value)).transpose()?,
            "--speed" => self.bytes_a_second = (!off).then(|| size(value)).transpose()?,
            "--hours" => self.hours = (!off).then(|| hours(value)).transpose()?,
            _ => bail!("there is no limit {name:?}, only --data, --speed and --hours"),
        }
        Ok(())
    }

    pub fn lines(&self) -> Vec<String> {
        let clock = |minute: u64| format!("{:02}:{:02}", minute / 60, minute % 60);
        vec![
            format!("Data a day: {}", self.bytes_a_day.map_or("no limit".into(), human_size)),
            format!("Speed:      {}", self.bytes_a_second.map_or("no limit".into(), |bytes| format!("{} a second", human_size(bytes)))),
            format!("Hours:      {}", self.hours.map_or("all day".into(), |(from, until)| format!("{} to {}", clock(from), clock(until)))),
        ]
    }

    /// In how many seconds there may be more, or None for right now.
    fn later(&self, used: u64, next: u64, now: NaiveDateTime) -> Option<u64> {
        let second = u64::from(now.num_seconds_from_midnight());
        let until = |minute: u64| (minute * 60 + DAY * 60 - second) % (DAY * 60);
        let closed = self.hours.and_then(|(from, to)| {
            let open = if from < to { (from * 60..to * 60).contains(&second) } else { second >= from * 60 || second < to * 60 };
            (!open).then(|| until(from))
        });
        // One song may be larger than what is left of a limit that nothing was used of yet.
        let used_up = self.bytes_a_day.filter(|limit| used >= *limit || (used > 0 && used + next > *limit)).map(|_| DAY * 60 - second);
        closed.max(used_up).map(|seconds| seconds.max(1))
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Used {
    day: String,
    bytes: u64,
}

struct Now {
    used: Used,
    saved: Instant,
    /// When the next bytes may move.
    free: Instant,
}

/// Every byte that is fetched or sent for a server passes here.
pub struct Gate {
    limits: PathBuf,
    used: PathBuf,
    now: Mutex<Now>,
}

impl Gate {
    pub fn new(limits: PathBuf, used: PathBuf) -> Self {
        let read = std::fs::read(&used).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let now = Instant::now();
        Self { limits, used, now: Mutex::new(Now { used: read, saved: now, free: now }) }
    }

    /// In how many seconds there may be more work of about `bytes`, or None for right now. The limits
    /// are read each time, so a change counts at once.
    pub fn later(&self, bytes: u64) -> Option<u64> {
        let now = Local::now().naive_local();
        let used = &self.now.lock().unwrap().used;
        let used = if used.day == now.date().to_string() { used.bytes } else { 0 };
        Limits::load(&self.limits).later(used, bytes, now)
    }

    /// Whether today's data is used up, so that a song that is coming in stops.
    pub fn spent(&self) -> bool {
        let used = &self.now.lock().unwrap().used;
        let used = if used.day == Local::now().date_naive().to_string() { used.bytes } else { 0 };
        Limits::load(&self.limits).bytes_a_day.is_some_and(|limit| used > limit)
    }

    /// Counts bytes that moved, and waits as long as the speed limit wants.
    pub fn pass(&self, bytes: u64) {
        let wait = self.count(bytes);
        std::thread::sleep(wait);
    }

    /// The same without the waiting, for those who wait in their own way.
    pub fn count(&self, bytes: u64) -> Duration {
        let mut state = self.now.lock().unwrap();
        let (now, today) = (Instant::now(), Local::now().date_naive().to_string());
        if state.used.day != today {
            state.used = Used { day: today, bytes: 0 };
        }
        state.used.bytes += bytes;
        if now.duration_since(state.saved) > Duration::from_secs(5) {
            self.save(&mut state);
        }
        let Some(speed) = Limits::load(&self.limits).bytes_a_second else { return Duration::ZERO };
        state.free = state.free.max(now) + Duration::from_secs_f64(bytes as f64 / speed as f64);
        // A few pieces may run ahead.
        state.free.duration_since(now).saturating_sub(Duration::from_millis(50))
    }

    fn save(&self, state: &mut Now) {
        state.saved = Instant::now();
        let _ = mint_sources::write_private(&self.used, &serde_json::to_vec(&state.used).unwrap_or_default(), 0o600);
    }

    pub fn flush(&self) {
        self.save(&mut self.now.lock().unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str, value: &str) -> Result<Limits> {
        let mut limits = Limits::default();
        limits.set(name, value).map(|()| limits)
    }

    #[test]
    fn limits_are_read_the_way_people_write_them() {
        assert_eq!(set("--data", "5GB").unwrap().bytes_a_day, Some(5_000_000_000));
        assert_eq!(set("--data", "1.5 g").unwrap().bytes_a_day, Some(1_500_000_000));
        assert_eq!(set("--speed", "800KB/s").unwrap().bytes_a_second, Some(800_000));
        assert_eq!(set("--hours", "22:00-07:30").unwrap().hours, Some((22 * 60, 7 * 60 + 30)));
        assert_eq!(set("--hours", "8-24").unwrap().hours, Some((8 * 60, 0)));
        assert_eq!(set("--data", "off").unwrap(), Limits::default());
        for (name, value) in [("--data", "5"), ("--data", "x"), ("--data", "1KB"), ("--hours", "7"), ("--hours", "7-7"), ("--hours", "25-3"), ("--hours", "7:61-9"), ("--x", "1GB")] {
            assert!(set(name, value).is_err(), "{name} {value}");
        }
    }

    #[test]
    fn later_says_when() {
        let at = |text: &str| NaiveDateTime::parse_from_str(&format!("2026-05-01 {text}"), "%Y-%m-%d %H:%M:%S").unwrap();
        let night = set("--hours", "22:00-07:00").unwrap();
        assert_eq!(night.later(0, 0, at("21:59:50")), Some(10));
        assert_eq!(night.later(0, 0, at("22:00:00")), None);
        assert_eq!(night.later(0, 0, at("06:59:59")), None);
        assert_eq!(night.later(0, 0, at("07:00:00")), Some(15 * 3600));
        let day = set("--hours", "08:00-18:00").unwrap();
        assert_eq!((day.later(0, 0, at("12:00:00")), day.later(0, 0, at("18:00:00"))), (None, Some(14 * 3600)));
        let data = set("--data", "1GB").unwrap();
        assert_eq!(data.later(999_000_000, 0, at("23:00:00")), None);
        assert_eq!(data.later(999_000_000, 2_000_000, at("23:00:00")), Some(3600));
        assert_eq!(data.later(0, 2_000_000_000, at("23:00:00")), None, "otherwise it would never come");
    }

    #[test]
    fn the_gate_counts_over_restarts_and_slows_down() {
        let dir = std::env::temp_dir().join(format!("mint-worker-gate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (limits, used) = (dir.join("limits.json"), dir.join("used.json"));
        let gate = Gate::new(limits.clone(), used.clone());
        gate.pass(900_000);
        gate.flush();
        let gate = Gate::new(limits.clone(), used);
        std::fs::write(&limits, r#"{"bytesADay": 1000000, "bytesASecond": 1000000}"#).unwrap();
        assert!(gate.later(50_000).is_none() && gate.later(200_000).is_some(), "a change counts at once");
        let started = Instant::now();
        (0..4).for_each(|_| gate.pass(100_000));
        assert!((Duration::from_millis(300)..Duration::from_secs(3)).contains(&started.elapsed()));
        assert!(gate.later(0).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
