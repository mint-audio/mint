//! What features tell Mint by themselves. Mint always holds one question open; the answer comes when something happened.
use super::*;
use mint_plugin::feature::{Entry, WAIT};
use std::collections::{BTreeMap, BTreeSet};

const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A plugin that is being replaced is away for a moment. Only after this many questions in vain it counts as trouble.
const PATIENT: u32 = 4;
/// However often a plugin has news, it is passed on once in this time; the rest comes together.
const BETWEEN: Duration = Duration::from_secs(1);
/// Members told one after the other, and how many places one event names.
const IN_A_ROW: usize = 16;
const MOST: usize = 50;

pub(super) async fn run(state: &State, id: &str) {
    let mut failed = 0;
    loop {
        let begun = Instant::now();
        let kit = match find(state, id).await {
            Ok(Some(kit)) if kit.enabled => kit,
            // Switched off, or no database: nothing to tell anybody.
            _ => {
                tokio::time::sleep(Duration::from_secs(if cfg!(test) { 1 } else { 5 })).await;
                continue;
            }
        };
        match listen(state, &kit).await {
            Ok(()) => {
                if failed >= PATIENT { kit.live.back.notify_waiters(); }
                failed = 0;
                tokio::time::sleep(BETWEEN.saturating_sub(begun.elapsed())).await;
            }
            Err(why) => {
                failed += 1;
                if failed >= PATIENT { kit.note(&state.db, why).await; }
                tokio::time::sleep(Duration::from_secs(1 << failed.min(5)).min(LONGEST_PAUSE) / 2).await;
            }
        }
    }
}

/// Asks once and passes on what there is. The error is for the admin page.
async fn listen(state: &State, kit: &Kit) -> Result<(), &'static str> {
    let (db, lost) = (&state.db, |_| "Mint’s database didn’t answer.");
    let known: Option<(Option<String>, i64)> = sqlx::query_as("SELECT epoch,after FROM plugin_features WHERE plugin_id=$1").bind(kit.plugin.id).fetch_optional(db).await.map_err(lost)?;
    let (epoch, after) = known.unwrap_or_default();
    let news = kit.program.news(epoch.as_deref(), after, WAIT).await.map_err(|why| ask::unreachable(&why))?;
    kit.settle(db).await;
    // It has started again, perhaps as a newer version.
    let anew = epoch.as_deref() != Some(&news.epoch);
    if anew {
        if kit.live.read_again(&kit.program) { publish_list(state).await; }
        kit.live.back.notify_waiters();
    }
    let after = if anew { 0 } else { after };
    let entries: Vec<&Entry> = news.entries.iter().filter(|entry| entry.n > after).collect();
    if entries.is_empty() && !anew { return Ok(()); }
    // As it is by now: an administrator may have switched it off while the question was open.
    if let Some(kit) = find(state, &kit.program.id).await.map_err(lost)?.filter(Kit::works) {
        pass_on(state, &kit, &entries).await.map_err(lost)?;
    }
    let last = entries.last().map_or(after, |entry| entry.n);
    sqlx::query("INSERT INTO plugin_features(plugin_id,epoch,after) VALUES($1,$2,$3) ON CONFLICT (plugin_id) DO UPDATE SET epoch=excluded.epoch,after=excluded.after")
        .bind(kit.plugin.id).bind(&news.epoch).bind(last).execute(db).await.map(drop).map_err(lost)
}

/// Messages in their order, then what changed: however much one answer says, each member hears of it once.
async fn pass_on(state: &State, kit: &Kit, entries: &[&Entry]) -> Result<(), sqlx::Error> {
    let mut changed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in entries {
        if let Some(notice) = &entry.notice { notices::tell(state, kit, &entry.to, notice).await?; }
        let places = changed.entry(&entry.to).or_default();
        for place in &entry.changed { if !places.contains(&place.as_str()) { places.push(place); } }
    }
    let page = |place: &str| kit.page(place.split('/').next().unwrap_or_default());
    let everybody = |place: &str| matches!(place, "home" | "panel" | "artist" | "companion") || page(place).is_some_and(|page| !page.admin);
    // All who are connected, without a list of who looks at what: an app only loads again what it shows.
    let (all, some) = (changed.remove("everyone").unwrap_or_default(), changed.remove("admins").unwrap_or_default());
    let (open, guarded): (Vec<&str>, Vec<&str>) = all.into_iter().partition(|place| everybody(place));
    let admins: Vec<&str> = guarded.into_iter().chain(some).filter(|place| everybody(place) || page(place).is_some()).collect();
    for (channel, places) in [("mint:members", open), ("mint:admin", admins)] {
        if !places.is_empty() { publish(state, channel, told(kit, places)).await; }
    }
    if changed.values().all(Vec::is_empty) { return Ok(()); }
    let names: Vec<&str> = changed.keys().copied().collect();
    let members: Vec<(String, Uuid, bool)> = sqlx::query_as(
        "SELECT m.alias,u.id,u.role='admin' FROM plugin_members m JOIN users u ON u.id=m.user_id WHERE m.plugin_id=$1 AND m.enabled AND m.alias=ANY($2) ORDER BY u.id",
    ).bind(kit.plugin.id).bind(names).fetch_all(&state.db).await?;
    for (at, (alias, user, admin)) in members.iter().enumerate() {
        // Every connection reads along, and one that falls behind is cut.
        if at > 0 && at % IN_A_ROW == 0 { tokio::time::sleep(Duration::from_millis(100)).await; }
        let places: Vec<&str> = changed[alias.as_str()].iter().copied().filter(|place| everybody(place) || *admin && page(place).is_some()).collect();
        if !places.is_empty() { publish_to(state, *user, told(kit, places)).await; }
    }
    Ok(())
}

/// What an app gets. Of very many items only their pages are named, which means each of them.
fn told(kit: &Kit, mut places: Vec<&str>) -> Value {
    if places.len() > MOST {
        places = places.into_iter().map(|place| place.split('/').next().unwrap_or_default()).collect::<BTreeSet<_>>().into_iter().collect();
    }
    json!({"id": kit.program.id, "changed": places})
}
