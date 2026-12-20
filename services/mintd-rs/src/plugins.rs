//! The plugins that run next to Mint: what is left without one, and what troubles them.

use std::{
    env,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use mint_plugin::{Local, Plugin, DOWNLOAD, MUSIC};
use tokio::{sync::watch, time::sleep};

/// What the launcher leaves out when imports are off.
const DOWNLOAD_SETTINGS: [&str; 3] = [
    "MINT_ACQUISITION_SOURCE",
    "MINT_ACQUISITION_AUTHORIZED",
    "MINT_MUSIC_VIDEOS",
];
const LISTS: &str = "MINT_API_SPOTIFY_IMPORT";
const LIST_UPLOADS: &str = "MINT_API_SPOTIFY_UPLOAD";
const ROLES: &str = "MINTD_ROLES";
const MUSIC_SEARCH: &str = "CATALOG_RS_YTMUSIC_SEARCH_ENABLED";
const LOOK: Duration = Duration::from_secs(5 * 60);

/// The plugins the launcher runs. What none of them can do is turned off here, for every part of
/// Mint alike, so call this before any thread starts: it changes the environment.
pub fn find() -> Local {
    let plugins = Local::from_env().unwrap_or_else(|error| {
        eprintln!("Mint runs without plugins: {error}.");
        Local::default()
    });
    let changes = without(&plugins, |name| env::var(name).ok());
    if plugins.catalogs().next().is_none() && changes.iter().any(|(name, _)| *name == ROLES) {
        eprintln!("Imports are on, but no plugin downloads songs, so songs can't be requested.");
    }
    for (name, value) in changes {
        match value {
            Some(value) => env::set_var(name, value),
            None => env::remove_var(name),
        }
    }
    plugins
}

type Change = (&'static str, Option<String>);

/// The settings that have to change for what no plugin does.
fn without(plugins: &Local, setting: impl Fn(&str) -> Option<String>) -> Vec<Change> {
    let roles = setting(ROLES).unwrap_or_default();
    let has = |wanted: &str| roles.split(',').any(|role| role.trim() == wanted);
    let mut changes = Vec::new();
    if plugins.first(MUSIC).is_none() && has("catalog") {
        changes.push((MUSIC_SEARCH, Some("false".to_owned())));
    }
    if plugins.first(DOWNLOAD).is_none() && imports(&roles, &setting) {
        // Lists can still come from plugins with music of their own. An administrator may add one
        // at any time, so the API finds out whether there is one.
        let lists = setting("MINT_PLUGINS").as_deref() != Some("false");
        let gone: &[&str] = if lists { &["acquisition"] } else { &["acquisition", "spotify-import"] };
        changes.push((ROLES, Some(without_roles(&roles, gone))));
        changes.extend(DOWNLOAD_SETTINGS.map(|name| (name, None)));
        if !lists {
            changes.extend([(LISTS, None), (LIST_UPLOADS, None)]);
        } else if setting(LISTS).as_deref() == Some("true") {
            changes.push((LISTS, Some("plugins".to_owned())));
        }
    }
    changes
}

/// Whether songs would be downloaded by a plugin. Lidarr needs none.
fn imports(roles: &str, setting: impl Fn(&str) -> Option<String>) -> bool {
    roles.split(',').any(|role| role.trim() == "acquisition")
        && matches!(
            setting("MINT_ACQUISITION_SOURCE").as_deref(),
            Some("native" | "cobalt")
        )
        && setting("MINT_ACQUISITION_AUTHORIZED").as_deref() == Some("true")
}

fn without_roles(roles: &str, gone: &[&str]) -> String {
    let left: Vec<_> = roles
        .split(',')
        .filter(|role| !gone.contains(&role.trim()))
        .collect();
    left.join(",")
}

/// Passes on what a plugin could not do by itself, such as updating its downloader.
pub(super) async fn watch_troubles(plugin: Plugin, mut stop: watch::Receiver<bool>) {
    // It may have started a little earlier than Mint.
    let mut seen = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_millis() as u64)
        .saturating_sub(10 * 60 * 1000);
    loop {
        // One that doesn't answer shows in the songs it can't bring.
        for message in new_troubles(&plugin, &mut seen).await {
            mint_native_api::telemetry::record("server", "error", &message, "mintd acquisition");
        }
        tokio::select! {
            _ = sleep(LOOK) => {}
            _ = stop.wait_for(|stopped| *stopped) => return,
        }
    }
}

async fn new_troubles(plugin: &Plugin, seen: &mut u64) -> Vec<String> {
    let Ok(about) = plugin.about().await else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for trouble in about.troubles {
        if trouble.at > *seen {
            *seen = trouble.at;
            found.push(trouble.message);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use mint_plugin::fake::Fake;

    #[test]
    fn only_imports_that_need_a_plugin_are_turned_off() {
        let roles = "api,index, acquisition,spotify-import";
        let set = |source: &'static str, authorized: &'static str| {
            move |name: &str| {
                Some(if name == "MINT_ACQUISITION_SOURCE" { source } else { authorized }.to_owned())
            }
        };
        assert!(imports(roles, set("native", "true")));
        assert!(imports(roles, set("cobalt", "true")));
        assert!(!imports(roles, set("lidarr", "true")));
        assert!(!imports(roles, set("native", "false")), "said so by its own check");
        assert!(!imports("api,index", set("native", "true")));
        assert_eq!(without_roles(roles, &["acquisition", "spotify-import"]), "api,index");
    }

    #[tokio::test]
    async fn what_no_plugin_does_is_off() {
        let given = |plugins: Option<&'static str>| {
            move |name: &str| match name {
                ROLES => Some("api,index,catalog,acquisition,spotify-import".to_owned()),
                "MINT_ACQUISITION_SOURCE" => Some("native".to_owned()),
                "MINT_PLUGINS" => plugins.map(str::to_owned),
                _ => Some("true".to_owned()),
            }
        };
        let changed = |local: &Local, plugins| {
            let changes = without(local, given(plugins));
            let of = |wanted: &str| changes.iter().find(|(name, _)| *name == wanted).map(|(_, value)| value.clone());
            (of(ROLES), of(LISTS), of(LIST_UPLOADS), of("MINT_MUSIC_VIDEOS"), of(MUSIC_SEARCH))
        };
        let some = |value: &str| Some(Some(value.to_owned()));

        assert!(without(&Fake::start().await.local(), given(None)).is_empty());
        let catalog = Fake::catalog("demo", "Demo").await.local();
        let kept = (some("api,index,catalog,spotify-import"), some("plugins"), None, Some(None), some("false"));
        assert_eq!(changed(&catalog, None), kept);
        assert_eq!(changed(&Local::default(), None), kept, "one on the web may still come");
        assert_eq!(
            changed(&Local::default(), Some("false")),
            (some("api,index,catalog"), Some(None), Some(None), Some(None), some("false"))
        );
    }

    #[tokio::test]
    async fn every_trouble_is_passed_on_once() {
        let mut fake = Fake::start().await;
        let plugin = fake.plugin();
        let mut seen = 0;
        assert!(new_troubles(&plugin, &mut seen).await.is_empty());
        fake.troubles().record("helper update failed: first");
        fake.troubles().record("helper update failed: second");
        assert_eq!(
            new_troubles(&plugin, &mut seen).await,
            ["helper update failed: first", "helper update failed: second"]
        );
        assert!(new_troubles(&plugin, &mut seen).await.is_empty());
        fake.stop().await;
        assert!(new_troubles(&plugin, &mut seen).await.is_empty());
    }
}
