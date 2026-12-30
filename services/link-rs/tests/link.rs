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
                "who" => {
                    // What it says is about another task, which knows of the call only if it is told.
                    let (link, cause) = (nettle.link.lock().unwrap().clone(), Link::cause());
                    let later = tokio::spawn(async move {
                        let lost = Link::cause().is_none();
                        Link::caused(cause, async move { link.emit(Event::new("note.added", "Later")) }).await;
                        lost
                    });
                    Ok(json!({ "plugin": [call.plugin, call.plugin_name], "person": call.person, "lost": later.await.unwrap_or_default() }))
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
            Act::new("who", "Say who asks").for_either(),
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

async fn until(what: &str, mut is: impl FnMut() -> bool) {
    for _ in 0..400 {
        if is() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("in vain: {what}");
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
    until("only what it asked for is wanted", || link.wanted("note.added") && !link.wanted("incident.opened")).await;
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

#[tokio::test]
async fn what_an_app_offers_can_change() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    assert_eq!(plugin.hello().await.offers.acts.len(), offers().acts.len());
    let mut less = offers();
    less.acts.truncate(1);
    link.offer(less);
    for _ in 0..200 {
        if plugin.hello().await.offers.acts.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(plugin.hello().await.offers.acts.len(), 1);
    assert_eq!(plugin.call("slow", json!({}), None).await.code, Some(Code::Missing));
}

#[tokio::test]
async fn what_happens_before_the_first_look_is_told_too() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["note.*"], &[]));
    let link = start(&folder, &nettle);
    assert!(link.wanted("incident.opened"), "nobody knows yet, so it is worth saying");
    link.emit(Event::new("incident.opened", "Not for it"));
    link.emit(Event::new("note.added", "First"));
    assert_eq!(plugin.hear("note.added").await.title, "First");
    assert!(plugin.heard().is_empty());
}

#[tokio::test]
async fn a_call_that_makes_no_sense_is_refused_and_the_next_is_done() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let _link = start(&folder, &nettle);
    plugin.give(json!({ "n": 1, "id": "a", "act": 7 }));
    plugin.give(json!({ "n": 2, "id": "b", "act": "who", "for": { "name": "Ada" } }));
    plugin.give(json!({ "n": 3, "id": "c", "act": "who", "for": "ada@example.org", "input": null }));
    plugin.give(json!({ "n": 4, "act": "who" }));
    plugin.give(json!({ "n": 5, "id": "d", "act": "who" }));
    assert_eq!(plugin.done("a").await.code, Some(Code::Wrong));
    assert_eq!(plugin.done("b").await.code, Some(Code::Nobody), "never in the name of the app instead");
    assert_eq!(plugin.done("c").await.output, json!({ "plugin": ["fake", "Fake"], "person": { "email": "ada@example.org" }, "lost": true }));
    assert_eq!(plugin.done("d").await.output["person"], json!(null));
    let causes = [plugin.hear("note.added").await.cause.unwrap(), plugin.hear("note.added").await.cause.unwrap()];
    assert!(causes.contains(&"c".to_owned()) && causes.contains(&"d".to_owned()), "also what was said by another task");
}

#[tokio::test]
async fn a_call_without_a_number_is_no_reason_to_ask_all_the_time() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.give(json!({ "id": "a", "act": "who" }));
    until("it says what is wrong", || link.status().first().is_some_and(|status| !status.up && status.trouble.as_ref().is_some_and(|trouble| trouble.contains("“n”")))).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(plugin.asked() < 6, "{} times", plugin.asked());
}

#[tokio::test]
async fn trouble_stays_until_the_same_thing_works_again() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.hello().await;
    // It greets the app and hears what happens, as if nothing was wrong.
    plugin.broken_at("calls");
    plugin.restart();
    link.emit(Event::new("incident.opened", "Hurry"));
    let calls = || link.status()[0].trouble.as_ref().is_some_and(|trouble| trouble.contains("link/calls"));
    until("it says so", calls).await;
    for _ in 0..40 {
        assert!(calls() && !link.status()[0].up);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    plugin.broken(false);
    until("all is well", || link.status()[0].up && link.status()[0].trouble.is_none()).await;
}

#[tokio::test]
async fn an_update_that_was_agreed_to_a_moment_ago_counts() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["note.add"]));
    let _link = start(&folder, &nettle);
    assert_eq!(plugin.call("who", json!({}), None).await.code, Some(Code::NotAsked));
    *nettle.programs.lock().unwrap() = vec![plugin.program(&["*"], &["note.add", "who"])];
    assert!(plugin.call("who", json!({}), None).await.ok);
}

#[tokio::test]
async fn files_that_cant_be_used_are_no_secret() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    std::fs::create_dir_all(folder.join("fake.calls")).unwrap();
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    until("it says so", || link.status().first().is_some_and(|status| status.id == "fake" && !status.up && status.trouble.as_ref().is_some_and(|trouble| trouble.contains("Nettle can’t be used")))).await;
    std::fs::remove_dir(folder.join("fake.calls")).unwrap();
    until("it goes on by itself", || link.status()[0].up).await;
    // A file where the folder should be.
    let app = App { id: "nettle".into(), name: "Nettle".into(), ..App::default() };
    std::fs::write(folder.join("file"), "").unwrap();
    assert!(Link::start(Options { app, offers: offers(), folder: folder.join("file"), header: ("x-nettle-plugin-protocol", "1") }, nettle).is_err());
}

#[tokio::test]
async fn it_doesnt_ask_all_the_time_while_nothing_can_be_written_down() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.hello().await;
    std::fs::remove_file(folder.join("fake.calls")).unwrap();
    std::fs::create_dir(folder.join("fake.calls")).unwrap();
    plugin.ask("one", "who", json!({}), None);
    until("it says so", || link.status()[0].trouble.is_some()).await;
    let before = plugin.asked();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(plugin.asked() - before < 10, "{} times", plugin.asked() - before);
    // As soon as there is room again, it is done.
    std::fs::remove_dir(folder.join("fake.calls")).unwrap();
    assert!(plugin.done("one").await.ok);
}

/// A change of its settings starts a plugin again, while it is still being worked for.
#[tokio::test]
async fn what_was_begun_is_told_after_the_next_start() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.hello().await;
    plugin.ask("one", "slow", json!({}), None);
    tokio::time::sleep(Duration::from_millis(150)).await;
    link.stop();
    let _again = start(&folder, &nettle);
    assert!(plugin.done("one").await.ok);
    assert_eq!(nettle.notes.load(Ordering::SeqCst), 1);
}

/// Another maker's plugin can get the same id. The launcher deletes the files then, also while the app runs.
#[tokio::test]
async fn whose_files_were_deleted_hears_nothing_from_before() {
    let (folder, before, after, nettle) = (folder(), Fake::start().await, Fake::start().await, Nettle::default());
    *nettle.programs.lock().unwrap() = vec![before.program(&["*"], &["slow", "note.add"])];
    let link = start(&folder, &nettle);
    before.hello().await;
    before.ask("still-going", "slow", json!({}), None);
    tokio::time::sleep(Duration::from_millis(150)).await;
    before.broken(true);
    link.emit(Event::new("incident.opened", "Only for the first"));
    until("both wait", || nettle.notes.load(Ordering::SeqCst) == 1 && link.status()[0].waiting == 1).await;

    for kind in ["events", "calls"] {
        std::fs::remove_file(folder.join(format!("fake.{kind}"))).unwrap();
    }
    // It may still take a moment until the app knows that there is another one.
    link.emit(Event::new("incident.opened", "Afterwards"));
    *nettle.programs.lock().unwrap() = vec![after.program(&["*"], &["slow", "note.add"])];
    after.hello().await;
    link.emit(Event::new("incident.opened", "Last"));
    until("the last one arrived", || after.heard().iter().any(|event| event.title == "Last")).await;
    assert_eq!(after.heard().iter().map(|event| event.title.as_str()).collect::<Vec<_>>(), ["Afterwards", "Last"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(after.told("still-going"), 0, "nor how something went that it never asked for");
    let kept = ["events", "calls"].map(|kind| std::fs::read_to_string(folder.join(format!("fake.{kind}"))).unwrap()).concat();
    assert!(!kept.contains("Only for the first") && !kept.contains("still-going"), "{kept}");
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn it_can_end() {
    let (folder, plugin, nettle) = (folder(), Fake::start().await, Nettle::default());
    nettle.programs.lock().unwrap().push(plugin.program(&["*"], &["*"]));
    let link = start(&folder, &nettle);
    plugin.hello().await;
    let other = link.clone();
    link.stop();
    plugin.restart();
    other.emit(Event::new("incident.opened", "To nobody"));
    plugin.ask("late", "who", json!({}), None);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(other.status().is_empty() && !other.wanted("incident.opened"));
    assert!(plugin.heard().is_empty() && plugin.told("late") == 0);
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
    assert_eq!((programs[0].name.as_str(), programs[1].name.as_str()), ("Vine", ""));
    assert!(programs[1].asks.hears("a.b") && !programs[1].asks.may("a.b"));
    assert!(Program::read(&file).is_empty(), "no file, no plugins");
}

#[test]
fn people_read_what_they_agree_to() {
    let offers = offers();
    let program = |hears: &[&str], acts: &[&str]| apothecary_link::Asks { version: 1, hears: hears.iter().map(|name| name.to_string()).collect(), acts: acts.iter().map(|name| name.to_string()).collect() };
    assert_eq!(program(&["incident.*"], &["note.add"]).sentences("Nettle", &offers), ["Hears when: an incident opened. With names and email addresses.", "Can: add a note, also in the name of members and with their rights."]);
    // What only a newer app has isn't agreed to unseen.
    assert_eq!(program(&["incident.*", "money.*"], &["note.add", "door.open"]).sentences("Nettle", &offers)[2], "Asks for what this Nettle doesn't know: money.*, door.open. A newer one may give it.");
    assert_eq!(program(&["*"], &["*"]).sentences("Nettle", &offers).len(), 2);
    assert!(offers.check().is_ok());
}
