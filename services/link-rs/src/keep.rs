//! What must outlive the app: events that haven't arrived yet, and which calls were begun and how they ended.
//! Two small files of lines per plugin. A line that was cut off when the computer went down is skipped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::{Asks, Code, Done, Event};

/// Events that a plugin didn't take are kept this long, and this many of them.
pub(crate) const EVENT_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
pub(crate) const EVENTS: usize = 10_000;
/// How long the files of a plugin stay after it is gone. It may be off for a while and come back.
const GONE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How many calls are remembered.
const CALLS: usize = 2_000;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum EventLine {
    Event(Box<Event>),
    Arrived(String),
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum CallLine {
    Begun(String),
    Done(Done),
    /// The plugin knows how it ended.
    Told(String),
}

fn private(path: &Path, truncate: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).write(true).append(!truncate).truncate(truncate);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let lines = BufReader::new(file).split(b'\n').collect::<io::Result<Vec<_>>>()?;
    Ok(lines.iter().filter_map(|line| serde_json::from_slice(line).ok()).collect())
}

/// Lines that are only ever added to, until the file is written anew.
struct Lines {
    path: PathBuf,
    file: Option<File>,
    count: usize,
}

impl Lines {
    /// Somebody deleted the file, which is there from the beginning: another maker's plugin has this id from now on, and what is in it
    /// is none of that one's business. If the whole folder is gone, or can't be read, that says nothing.
    fn deleted(&self) -> bool {
        matches!(self.path.try_exists(), Ok(false)) && self.path.parent().is_some_and(Path::is_dir)
    }

    fn add<T: Serialize>(&mut self, line: &T) -> io::Result<()> {
        if self.file.is_none() {
            let mut file = private(&self.path, false)?;
            // Behind a line that was cut off, a new one would be lost with it.
            file.write_all(b"\n")?;
            self.file = Some(file);
        }
        let mut bytes = serde_json::to_vec(line)?;
        bytes.push(b'\n');
        self.count += 1;
        let written = self.file.as_mut().map_or(Ok(()), |file| file.write_all(&bytes));
        if written.is_err() {
            // A part of it can be there, so the next one begins on a line of its own.
            self.file = None;
        }
        written
    }

    fn renew<T: Serialize>(&mut self, lines: impl Iterator<Item = T>) -> io::Result<()> {
        // If it can't be done now, it is tried after as many lines again, and not with each one.
        self.count = 0;
        self.count = self.write_anew(lines)?;
        Ok(())
    }

    fn write_anew<T: Serialize>(&mut self, lines: impl Iterator<Item = T>) -> io::Result<usize> {
        // Each file has its own, since events and calls can be written anew at the same time.
        let mut next = self.path.clone().into_os_string();
        next.push(".next");
        let next = PathBuf::from(next);
        let mut bytes = Vec::new();
        let mut count = 0;
        for line in lines {
            serde_json::to_writer(&mut bytes, &line)?;
            bytes.push(b'\n');
            count += 1;
        }
        let written = private(&next, true).and_then(|mut file| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&next, &self.path)
        });
        if let Err(error) = written {
            // Half a file would take the last room of a full disk.
            let _ = fs::remove_file(&next);
            return Err(error);
        }
        self.file = None;
        Ok(count)
    }
}

/// An error if nothing can be written there.
pub(crate) fn writable(folder: &Path) -> io::Result<()> {
    let try_it = folder.join(".try");
    private(&try_it, true)?;
    fs::remove_file(try_it)
}

/// Removes the files of plugins that were gone for so long that nothing in them counts any more. Those that are here
/// get a new date, also if nothing happens to them.
pub(crate) fn sweep(folder: &Path, here: impl Fn(&str) -> bool) {
    for file in fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
        let ours = file.extension().is_some_and(|end| end == "events" || end == "calls");
        let Some(id) = file.file_stem().and_then(|id| id.to_str()).filter(|_| ours) else { continue };
        if here(id) {
            let _ = OpenOptions::new().append(true).open(&file).and_then(|file| file.set_modified(SystemTime::now()));
        } else if file.metadata().and_then(|about| about.modified()).is_ok_and(|then| then.elapsed().is_ok_and(|age| age > GONE)) {
            let _ = fs::remove_file(&file);
        }
    }
}

/// Events on their way to one plugin, the oldest first.
pub(crate) struct Waiting {
    lines: Lines,
    events: VecDeque<Event>,
    /// How many were given up since the start.
    pub dropped: u64,
}

impl Waiting {
    pub fn open(folder: &Path, plugin: &str) -> io::Result<Self> {
        let path = folder.join(format!("{plugin}.events"));
        let (mut events, mut arrived) = (VecDeque::new(), HashSet::new());
        for line in read::<EventLine>(&path)? {
            match line {
                EventLine::Event(event) => events.push_back(*event),
                EventLine::Arrived(id) => drop(arrived.insert(id)),
            }
        }
        events.retain(|event| !arrived.contains(&event.id));
        let mut lines = Lines { path, file: None, count: 0 };
        lines.renew(events.iter().map(|event| EventLine::Event(Box::new(event.clone()))))?;
        Ok(Self { lines, events, dropped: 0 })
    }

    /// Forgets everything if the file was deleted, and begins a new one.
    fn look(&mut self) -> io::Result<()> {
        if !self.lines.deleted() {
            return Ok(());
        }
        self.events.clear();
        self.renew()
    }

    /// Drops what the plugin no longer asks to hear.
    pub fn only(&mut self, asks: &Asks) -> io::Result<()> {
        self.look()?;
        let before = self.events.len();
        self.events.retain(|event| asks.hears(&event.event));
        if self.events.len() == before { Ok(()) } else { self.renew() }
    }

    fn renew(&mut self) -> io::Result<()> {
        self.lines.renew(self.events.iter().map(|event| EventLine::Event(Box::new(event.clone()))))
    }

    /// Even if the disk is full, the event is still on its way for as long as the app runs.
    pub fn add(&mut self, event: Event, now: i64) -> io::Result<()> {
        let written = self.look().and_then(|()| self.lines.add(&EventLine::Event(Box::new(event.clone()))));
        self.events.push_back(event);
        self.tidy(now);
        // Nobody takes any for now. What was given up doesn't stay in the file.
        if self.lines.count > EVENTS && self.lines.count > self.events.len() * 2 {
            return self.renew();
        }
        written
    }

    pub fn tidy(&mut self, now: i64) {
        while self.events.len() > EVENTS || self.events.front().is_some_and(|event| event.at < now - EVENT_AGE_MS) {
            if let Some(event) = self.events.pop_front() {
                let _ = self.lines.add(&EventLine::Arrived(event.id));
                self.dropped += 1;
            }
        }
    }

    pub fn first(&self, most: usize, bytes: usize) -> Vec<Event> {
        let mut room = bytes;
        let fits = |event: &&Event| {
            let size = serde_json::to_vec(event).map_or(0, |event| event.len());
            let fits = size <= room;
            room = room.saturating_sub(size);
            fits
        };
        let some: Vec<_> = self.events.iter().take(most).take_while(fits).cloned().collect();
        // One that is too large by itself still has to leave, or nothing ever would.
        if some.is_empty() { self.events.front().cloned().into_iter().collect() } else { some }
    }

    pub fn arrived(&mut self, events: &[Event]) -> io::Result<()> {
        self.look()?;
        let ids: HashSet<_> = events.iter().map(|event| event.id.as_str()).collect();
        self.events.retain(|event| !ids.contains(event.id.as_str()));
        events.iter().try_for_each(|event| self.lines.add(&EventLine::Arrived(event.id.clone())))?;
        if self.lines.count > 200 && self.lines.count > self.events.len() * 2 { self.renew() } else { Ok(()) }
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }
}

/// What a plugin asked for, so that nothing is done twice.
pub(crate) struct Work {
    lines: Lines,
    order: VecDeque<String>,
    /// None while it is being done.
    calls: HashMap<String, Option<Done>>,
    /// Ended, but the plugin doesn't know yet.
    untold: VecDeque<String>,
}

pub(crate) enum Begin {
    New,
    /// It is being done right now.
    Busy,
    Known,
}

impl Work {
    /// `app` is the app's name, for the sentence about calls that were interrupted.
    pub fn open(folder: &Path, plugin: &str, app: &str) -> io::Result<Self> {
        let path = folder.join(format!("{plugin}.calls"));
        let mut work = Self { lines: Lines { path, file: None, count: 0 }, order: VecDeque::new(), calls: HashMap::new(), untold: VecDeque::new() };
        for line in read::<CallLine>(&work.lines.path)? {
            match line {
                CallLine::Begun(id) => work.know(&id, None),
                CallLine::Done(done) => {
                    let id = done.id.clone();
                    work.know(&id, Some(done));
                    work.untold.push_back(id);
                }
                CallLine::Told(id) => work.untold.retain(|untold| *untold != id),
            }
        }
        for (id, done) in &mut work.calls {
            if done.is_none() {
                let error = format!("{app} stopped while it did this. Look there whether it was done");
                *done = Some(Done { id: id.clone(), code: Some(Code::Unsure), error, ..Done::default() });
                work.untold.push_back(id.clone());
            }
        }
        let calls = &work.calls;
        work.untold.retain(|id| calls.contains_key(id));
        work.renew()?;
        Ok(work)
    }

    fn renew(&mut self) -> io::Result<()> {
        let mut lines = Vec::new();
        for id in &self.order {
            match self.calls.get(id) {
                Some(Some(done)) => {
                    lines.push(CallLine::Done(done.clone()));
                    if !self.untold.contains(id) {
                        lines.push(CallLine::Told(id.clone()));
                    }
                }
                Some(None) => lines.push(CallLine::Begun(id.clone())),
                None => {}
            }
        }
        self.lines.renew(lines.into_iter())
    }

    /// Forgets everything if the file was deleted, and begins a new one.
    pub fn look(&mut self) -> io::Result<()> {
        if !self.lines.deleted() {
            return Ok(());
        }
        self.order.clear();
        self.calls.clear();
        self.untold.clear();
        self.renew()
    }

    fn know(&mut self, id: &str, done: Option<Done>) {
        if self.calls.insert(id.into(), done).is_none() {
            self.order.push_back(id.into());
        }
        while self.order.len() > CALLS {
            // Never forget one that is still being done or that the plugin still waits for.
            let old = self.order.iter().position(|id| matches!(self.calls.get(id), Some(Some(_))) && !self.untold.contains(id));
            match old.and_then(|at| self.order.remove(at)) {
                Some(id) => drop(self.calls.remove(&id)),
                None => break,
            }
        }
    }

    /// Writes down that it is begun. Fails if that can't be written: then it mustn't be begun.
    pub fn begin(&mut self, id: &str) -> io::Result<Begin> {
        self.look()?;
        match self.calls.get(id) {
            Some(None) => return Ok(Begin::Busy),
            Some(Some(_)) => {
                // It asks again, so it can't have heard.
                if !self.untold.iter().any(|untold| untold == id) {
                    self.untold.push_back(id.into());
                }
                return Ok(Begin::Known);
            }
            None => {}
        }
        self.lines.add(&CallLine::Begun(id.into()))?;
        self.know(id, None);
        Ok(Begin::New)
    }

    pub fn done(&mut self, done: Done) -> io::Result<()> {
        let looked = self.look();
        if !self.calls.contains_key(&done.id) {
            // Whoever asked for it is gone.
            return looked;
        }
        let written = self.lines.add(&CallLine::Done(done.clone()));
        self.untold.push_back(done.id.clone());
        let id = done.id.clone();
        self.know(&id, Some(done));
        written
    }

    pub fn untold(&self, most: usize) -> Vec<Done> {
        self.untold.iter().take(most).filter_map(|id| self.calls.get(id).cloned().flatten()).collect()
    }

    pub fn told(&mut self, all: &[Done]) -> io::Result<()> {
        self.look()?;
        let all: Vec<_> = all.iter().filter(|done| self.calls.contains_key(&done.id)).collect();
        self.untold.retain(|id| !all.iter().any(|done| done.id == *id));
        for done in all {
            self.lines.add(&CallLine::Told(done.id.clone()))?;
        }
        if self.lines.count > CALLS * 4 { self.renew() } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("apothecary-link-{}-{name}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn event(id: &str, at: i64) -> Event {
        Event { id: id.into(), at, ..Event::new("a.b", id) }
    }

    #[test]
    fn events_wait_through_a_restart() {
        let folder = folder("events");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        for id in ["a", "b", "c"] {
            waiting.add(event(id, 1_000), 1_000).unwrap();
        }
        let first = waiting.first(2, 1 << 20);
        waiting.arrived(&first[..1]).unwrap();
        drop(waiting);
        // The computer went down in the middle of a line.
        private(&folder.join("p.events"), false).unwrap().write_all(b"{\"event\":{\"id\":\"half").unwrap();
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        assert_eq!(waiting.first(9, 1 << 20).iter().map(|event| event.id.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        waiting.add(event("d", 2_000), 2_000).unwrap();
        assert_eq!(Waiting::open(&folder, "p").unwrap().len(), 3);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn old_ones_and_too_many_are_given_up() {
        let folder = folder("old");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        waiting.add(event("old", 0), 0).unwrap();
        waiting.add(event("new", EVENT_AGE_MS + 1), EVENT_AGE_MS + 1).unwrap();
        assert_eq!((waiting.len(), waiting.dropped), (1, 1));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn files_of_plugins_that_are_gone_go_too() {
        let folder = folder("gone");
        let long_ago = SystemTime::now() - GONE - Duration::from_secs(60);
        for (name, old) in [("here.events", true), ("here.calls", true), ("gone.events", true), ("gone.calls", true), ("off.events", false), ("notes.txt", true)] {
            let file = private(&folder.join(name), true).unwrap();
            if old {
                file.set_modified(long_ago).unwrap();
            }
        }
        sweep(&folder, |id| id == "here");
        let left = || {
            let mut left: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            left.sort();
            left
        };
        assert_eq!(left(), ["here.calls", "here.events", "notes.txt", "off.events"]);
        sweep(&folder, |_| false);
        assert_eq!(left().len(), 4, "those that were here a moment ago stay");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_batch_has_a_size_and_never_stays_empty() {
        let folder = folder("size");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        for id in ["a", "b", "c"] {
            waiting.add(event(id, 0).text("x".repeat(1_000)), 0).unwrap();
        }
        assert_eq!(waiting.first(50, 2_500).len(), 2);
        assert_eq!(waiting.first(50, 10).len(), 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn nothing_is_done_twice() {
        let folder = folder("calls");
        let mut work = Work::open(&folder, "p", "Nettle").unwrap();
        assert!(matches!(work.begin("one").unwrap(), Begin::New));
        assert!(matches!(work.begin("one").unwrap(), Begin::Busy));
        work.done(Done { id: "one".into(), ok: true, ..Done::default() }).unwrap();
        assert!(matches!(work.begin("two").unwrap(), Begin::New));
        // Nettle is killed while it does the second.
        drop(work);
        let mut work = Work::open(&folder, "p", "Nettle").unwrap();
        let mut untold = work.untold(9);
        untold.sort_by(|a, b| a.id.cmp(&b.id));
        assert!(untold[0].ok);
        assert_eq!((untold[1].id.as_str(), untold[1].code), ("two", Some(Code::Unsure)));
        work.told(&untold).unwrap();
        drop(work);
        let mut work = Work::open(&folder, "p", "Nettle").unwrap();
        assert!(work.untold(9).is_empty());
        assert!(matches!(work.begin("one").unwrap(), Begin::Known));
        assert_eq!(work.untold(9).len(), 1, "it asked again, so it is told again");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn it_forgets_the_oldest_but_nothing_open() {
        let folder = folder("many");
        let mut work = Work::open(&folder, "p", "Nettle").unwrap();
        work.begin("open").unwrap();
        for n in 0..CALLS + 10 {
            let id = format!("n{n}");
            work.begin(&id).unwrap();
            let done = Done { id, ok: true, ..Done::default() };
            work.done(done.clone()).unwrap();
            work.told(&[done]).unwrap();
        }
        assert_eq!(work.order.len(), CALLS);
        assert!(matches!(work.begin("open").unwrap(), Begin::Busy));
        assert!(matches!(work.begin("n0").unwrap(), Begin::New));
        fs::remove_dir_all(folder).unwrap();
    }
    #[test]
    fn the_file_doesnt_grow_while_nobody_takes_anything() {
        let folder = folder("grow");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        for n in 0..EVENTS * 4 {
            waiting.add(event(&format!("{n}"), 1_000), 1_000).unwrap();
        }
        assert!(waiting.len() == EVENTS && waiting.lines.count <= EVENTS * 3, "{}", waiting.lines.count);
        drop(waiting);
        let waiting = Waiting::open(&folder, "p").unwrap();
        assert_eq!((waiting.len(), waiting.events[0].id.as_str()), (EVENTS, (EVENTS * 3).to_string().as_str()));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_written_anew_isnt_tried_with_each_event() {
        let folder = folder("anew");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        fs::create_dir(folder.join("p.events.next")).unwrap();
        let failed = (0..EVENTS * 4).filter(|n| waiting.add(event(&n.to_string(), 1_000), 1_000).is_err()).count();
        assert!((1..=4).contains(&failed), "{failed}");
        // What arrived is known all the same.
        let first = waiting.first(1, 1 << 20);
        waiting.arrived(&first).unwrap();
        fs::remove_dir(folder.join("p.events.next")).unwrap();
        assert_eq!(Waiting::open(&folder, "p").unwrap().len(), EVENTS - 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn both_files_can_be_written_anew_at_once() {
        let folder = folder("both");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        let mut work = Work::open(&folder, "p", "Nettle").unwrap();
        for n in 0..50 {
            waiting.add(event(&format!("e{n}"), 1_000), 1_000).unwrap();
            work.begin(&format!("c{n}")).unwrap();
            let done = Done { id: format!("c{n}"), ok: true, ..Done::default() };
            work.done(done.clone()).unwrap();
            work.told(&[done]).unwrap();
        }
        let start = std::sync::Barrier::new(2);
        for _ in 0..100 {
            std::thread::scope(|scope| {
                scope.spawn(|| { start.wait(); waiting.renew().unwrap(); });
                scope.spawn(|| { start.wait(); work.renew().unwrap(); });
            });
        }
        assert_eq!(Waiting::open(&folder, "p").unwrap().len(), 50);
        let mut work = Work::open(&folder, "p", "Nettle").unwrap();
        assert!((0..50).all(|n| matches!(work.begin(&format!("c{n}")).unwrap(), Begin::Known)));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_comes_after_a_full_disk_isnt_lost() {
        let folder = folder("full");
        let mut waiting = Waiting::open(&folder, "p").unwrap();
        waiting.add(event("a", 1_000), 1_000).unwrap();
        // Half a line got there, and then no more: this file can only be read.
        waiting.lines.file.as_mut().unwrap().write_all(b"{\"event\":{\"id\":").unwrap();
        waiting.lines.file = Some(File::open(folder.join("p.events")).unwrap());
        assert!(waiting.add(event("b", 1_000), 1_000).is_err());
        waiting.add(event("c", 1_000), 1_000).unwrap();
        drop(waiting);
        let ids: Vec<_> = Waiting::open(&folder, "p").unwrap().events.into_iter().map(|event| event.id).collect();
        assert_eq!(ids, ["a", "c"]);
        fs::remove_dir_all(folder).unwrap();
    }
}
