//! An app and a plugin that talk to each other for real, over HTTP.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apothecary_link::fake::Fake;
use apothecary_link::{Act, Answer, App, Call, Code, Event, Field, Happening, Host, Link, Offers, Options, Person, Program, Programs, Refusal};
use serde_json::json;

#[derive(Clone, Default)]
struct Nettle {
    programs: Arc<Mutex<Vec<Program>>>,
    notes: Arc<AtomicUsize>,
    link: Arc<Mutex<Link>>,
}

impl Host for Nettle {
    fn programs(&self) -> Programs {
        let programs = self.programs.lock().unwrap().clone();
        Box::pin(async move { programs })
    }

    fn act(&self, call: Call) -> Answer {
        let nettle = self.clone();
        Box::pin(async move {
            match call.act.as_str() {
                "note.add" => {
                    let person = call.person.clone().unwrap_or_default();
                    if person.email.as_deref() != Some("ada@example.org") {
                        return Err(Refusal::nobody());
                    }
                    let n = nettle.notes.fetch_add(1, Ordering::SeqCst) + 1;
                    let link = nettle.link.lock().unwrap().clone();
                    link.emit(Event::new("note.added", call.text("text").unwrap_or_default()));
                    Ok(json!({ "id": n }))
                }
                "slow" => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    nettle.notes.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({}))
                }
                "crash" => panic!("on purpose"),
                _ => Err(Refusal::missing("?")),
            }
        })
    }
}

fn offers() -> Offers {
    Offers {
        events: vec![Happening::new("incident.opened", "An incident opened").with("ref", "Its number"), Happening::new("note.added", "Somebody added a note")],
        acts: vec![
            Act::new("note.add", "Add a note").for_person().field(Field::text("text", "Text")).gives("id", "Its number"),
            Act::new("slow", "Take a while"),
            Act::new("crash", "Break"),
        ],
    }
}

fn folder() -> PathBuf {
    std::env::temp_dir().join(format!("apothecary-link-test-{}", uuid::Uuid::new_v4()))
}

fn start(folder: &Path, nettle: &Nettle) -> Link {
    let app = App { id: "nettle".into(), name: "Nettle".into(), version: "1.0.0".into(), address: "https://nettle.example.org".into() };
    let link = Link::start(Options { app, offers: offers(), folder: folder.to_path_buf(), header: ("x-nettle-plugin-protocol", "1") }, nettle.clone()).unwrap();
    *nettle.link.lock().unwrap() = link.clone();
    link
}

async fn wanted(link: &Link, event: &str) {
    for _ in 0..200 {
        if link.wanted(event) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("nobody wants {event}");
}

#[tokio::test]
async fn it_hears_and_does() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["note.*", "crash", "unknown"]));
    let link = start(&folder, &nettle);
    let hello = plugin.hello().await;
    assert_eq!((hello.app.id.as_str(), hello.offers.events.len(), hello.offers.acts.len()), ("nettle", 2, 2), "it only learns of what it may");

    link.emit(Event::new("incident.opened", "Shop is down").data("ref", 7).by(Person::new("Ada", "ada@example.org")));
    let event = plugin.hear("incident.opened").await;
    assert_eq!((event.title.as_str(), &event.data["ref"], event.cause), ("Shop is down", &json!(7), None));
    assert!(!event.id.is_empty() && event.at > 0);

    let done = plugin.call("note.add", json!({ "text": "On it" }), Some("ada@example.org")).await;
    assert_eq!((done.ok, &done.output), (true, &json!({ "id": 1 })));
    assert_eq!(plugin.hear("note.added").await.cause, Some(done.id), "what it did itself says so");

    for (act, input, person, code) in [
        ("note.add", json!({ "text": "x" }), Some("mallory@example.org"), Code::Nobody),
        ("note.add", json!({ "text": "x" }), None, Code::Wrong),
        ("note.add", json!({}), Some("ada@example.org"), Code::Wrong),
        ("slow", json!({}), None, Code::NotAsked),
        ("unknown", json!({}), None, Code::Missing),
        ("crash", json!({}), None, Code::Broken),
    ] {
        let done = plugin.call(act, input, person).await;
        assert_eq!((done.ok, done.code), (false, Some(code)), "{act}: {}", done.error);
        assert!(!done.error.is_empty());
    }
    assert_eq!(nettle.notes.load(Ordering::SeqCst), 1);
    assert!(link.status()[0].up);
}

#[tokio::test]
async fn it_only_hears_what_it_asked_for() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["note.added"], &[]));
    let link = start(&folder, &nettle);
    wanted(&link, "note.added").await;
    assert!(!link.wanted("incident.opened"));
    link.emit(Event::new("incident.opened", "Secret"));
    link.emit(Event::new("note.added", "Hello"));
    plugin.hear("note.added").await;
    assert!(plugin.heard().is_empty());
}

#[tokio::test]
async fn the_same_call_is_done_once_also_after_a_restart_of_the_plugin() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.hello().await;
    plugin.ask("same", "slow", json!({}), None);
    plugin.ask("same", "slow", json!({}), None);
    plugin.done("same").await;
    // It forgot everything, so it gives out its calls once more.
    plugin.restart();
    link.emit(Event::new("incident.opened", "Hurry"));
    plugin.hello().await;
    plugin.hear("incident.opened").await;
    for _ in 0..100 {
        if plugin.told("same") > 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(plugin.told("same") > 1, "it is told again how it ended");
    assert_eq!(nettle.notes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn events_wait_while_the_plugin_is_out_of_order_and_while_the_app_is_down() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.hello().await;
    plugin.broken(true);
    for n in 0..3 {
        link.emit(Event::new("incident.opened", format!("Number {n}")));
    }
    for _ in 0..100 {
        if link.status()[0].trouble.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let status = &link.status()[0];
    assert_eq!((status.up, status.waiting), (false, 3));
    assert!(status.trouble.as_ref().unwrap().contains("500"));

    // The app stops, and another one begins with the same folder.
    let old = std::mem::take(&mut *nettle.link.lock().unwrap());
    nettle.programs.lock().unwrap().clear();
    for _ in 0..200 {
        if old.status().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    plugin.broken(false);
    let nettle = Nettle::default();
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let _link = start(&folder, &nettle);
    let mut titles = Vec::new();
    for _ in 0..3 {
        titles.push(plugin.hear("incident.opened").await.title);
    }
    assert_eq!(titles, ["Number 0", "Number 1", "Number 2"]);
}

#[test]
fn the_launchers_file_is_read_in_both_dialects() {
    let file = std::env::temp_dir().join(format!("apothecary-link-{}.json", uuid::Uuid::new_v4()));
    let entries = json!([
        { "id": "vine", "name": "Vine", "url": "http://127.0.0.1:4100", "token": "t", "does": ["link"], "link": { "version": 1, "hears": ["*"], "acts": ["*"] } },
        { "id": "other", "url": "http://127.0.0.1:4101/v1/", "token": "t", "link": { "version": 1, "hears": ["a.b"] } },
        { "id": "without", "url": "http://127.0.0.1:4102", "token": "t", "does": ["check"] },
        { "nonsense": true },
    ]);
    std::fs::write(&file, entries.to_string()).unwrap();
    let programs = Program::read(&file);
    std::fs::remove_file(&file).unwrap();
    assert_eq!(programs.iter().map(|program| program.url.as_str()).collect::<Vec<_>>(), ["http://127.0.0.1:4100/v1/", "http://127.0.0.1:4101/v1/"]);
    assert!(programs[1].asks.hears("a.b") && !programs[1].asks.may("a.b"));
    assert!(Program::read(&file).is_empty(), "no file, no plugins");
}

#[test]
fn people_read_what_they_agree_to() {
    let offers = offers();
    let program = |hears: &[&str], acts: &[&str]| apothecary_link::Asks { version: 1, hears: hears.iter().map(|name| name.to_string()).collect(), acts: acts.iter().map(|name| name.to_string()).collect() };
    assert_eq!(program(&["incident.*"], &["note.add"]).sentences("Nettle", &offers), ["Hears when: an incident opened. With names and email addresses.", "Can: add a note, also in the name of members."]);
    assert_eq!(program(&["*"], &["*"]).sentences("Nettle", &offers).len(), 2);
    assert!(offers.check().is_ok());
}
