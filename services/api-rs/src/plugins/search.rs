//! Searching all plugins at once. Each has the same right to be found: the best of every one comes first, then the second
//! best, always in the order of the plugins. One that is slow or broken only leaves its own part empty.
use super::*;
use futures_util::{stream::FuturesUnordered, StreamExt};

/// How long a search waits for plugins that haven't answered before. They go on answering for the next one. As soon as
/// one plugin has found something, the others only get `PATIENCE`.
const WAIT: Duration = Duration::from_secs(8);
/// How far a catalog can be leafed through.
const DEEPEST: usize = 1000;

/// Where the next page starts in one plugin's catalog.
type Mark = (Uuid, String, usize);

struct Asked { plugin: Plugin, catalog: Catalog, skip: usize }

struct Found { plugin: Plugin, catalog: Catalog, skip: usize, shelf: Option<Shelf> }

/// `all`: nobody sits and waits, so everyone gets the time.
async fn ask(db: &PgPool, words: &str, asked: Vec<Asked>, all: bool) -> Vec<Found> {
    let begun = tokio::time::Instant::now();
    let mut found: Vec<Found> = asked.into_iter().map(|Asked { plugin, catalog, skip }| Found { plugin, catalog, skip, shelf: None }).collect();
    let mut waiting: FuturesUnordered<_> = found.iter().enumerate().map(|(at, Found { plugin, catalog, skip, .. })| {
        let (db, words, plugin, catalog, skip) = (db.clone(), words.to_owned(), plugin.clone(), catalog.clone(), *skip);
        // On its own, so that a slow plugin's answer is kept for next time.
        let work = tokio::spawn(async move { plugin.list(&db, &catalog, Some(&words), skip).await.ok() });
        async move { (at, work.await.ok().flatten()) }
    }).collect();
    let mut wait = WAIT;
    while let Ok(Some((at, shelf))) = tokio::time::timeout_at(begun + wait, waiting.next()).await {
        found[at].shelf = shelf;
        let mut theirs = found.iter().filter(|one| one.plugin.id == found[at].plugin.id).map(|one| one.shelf.as_ref());
        let complete = theirs.clone().all(|shelf| shelf.is_some()) && theirs.any(|shelf| shelf.is_some_and(|shelf| !shelf.items.is_empty()));
        if complete && !all { wait = PATIENCE; }
    }
    found
}

/// One from each list, then another round.
fn in_turn<T>(lists: Vec<Vec<T>>) -> Vec<T> {
    let mut lists: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    let mut all = Vec::new();
    loop {
        let before = all.len();
        all.extend(lists.iter_mut().filter_map(Iterator::next));
        if all.len() == before { return all; }
    }
}

/// What each plugin has of one kind, in the order of the plugins and without what it says twice.
fn of_each<'a>(found: &'a [Found], kind: &str) -> Vec<(&'a Plugin, Vec<&'a Item>)> {
    let mut each: Vec<(&Plugin, Vec<&Item>)> = Vec::new();
    for Found { plugin, shelf, .. } in found {
        if each.last().is_none_or(|(other, _)| other.id != plugin.id) { each.push((plugin, Vec::new())); }
        let Some((_, items)) = each.last_mut() else { continue };
        for item in shelf.iter().flat_map(|shelf| &shelf.items).filter(|item| item.kind == kind) {
            if !items.iter().any(|other| other.id == item.id) { items.push(item); }
        }
    }
    each
}

pub(super) async fn show(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let session = match member(&state, &headers, false).await { Ok(session) => session, Err(response) => return response };
    let given: HashMap<String, String> = url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes()).into_owned().collect();
    let words = given.get("q").map(|words| words.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    if words.is_empty() || words.len() > 256 { return fail(StatusCode::BAD_REQUEST, "Enter something to search for."); }
    let Some(kind) = given.get("kind") else { return reply(StatusCode::OK, json!({"shelves": shelves(&state, session.user_id, Some(&words)).await})) };
    let kinds: Vec<&str> = KINDS.into_iter().filter(|one| kind == "all" || one == kind).collect();
    let page = given.get("page").map(|page| URL_SAFE_NO_PAD.decode(page).ok().and_then(|page| serde_json::from_slice::<Vec<Mark>>(&page).ok()));
    if kinds.is_empty() || page.as_ref().is_some_and(|page| page.is_none() || kinds.len() > 1) { return fail(StatusCode::BAD_REQUEST, "Search again."); }
    match results(&state, session.user_id, &words, &kinds, page.flatten()).await {
        Ok(found) => reply(StatusCode::OK, found),
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "Search didn’t work. Try again."),
    }
}

/// How the apps get something a plugin has.
pub(super) fn row(plugin: &Plugin, item: &Item, here: &HashMap<String, Value>) -> Value {
    let id = plugin.id(item.kind, &item.id);
    json!({"kind": item.kind, "provider_id": id, "title": item.name, "artist": item.artist.as_deref().unwrap_or_default(), "album": item.album, "year": item.year,
        "thumbnail_url": plugin.cover(item), "duration_seconds": item.duration, "artist_ids": plugin.artist_ids(item), "explicit": item.is_explicit(),
        "importable": item.kind == "song" && plugin.manifest.offers("stream"), "library": here.get(&id), "origin": plugin.origin(item)})
}

async fn results(state: &State, user: Uuid, words: &str, kinds: &[&str], page: Option<Vec<Mark>>) -> Result<Value, sqlx::Error> {
    let asked = enabled(state).await.into_iter().flat_map(|plugin| {
        let catalogs: Vec<Catalog> = plugin.searches().filter(|catalog| kinds.contains(&catalog.kind)).cloned().collect();
        catalogs.into_iter().map(move |catalog| Asked { plugin: plugin.clone(), catalog, skip: 0 })
    }).filter_map(|asked| {
        let Some(page) = &page else { return Some(asked) };
        let (_, _, skip) = page.iter().find(|(plugin, catalog, _)| *plugin == asked.plugin.id && *catalog == asked.catalog.id)?;
        (asked.catalog.skip && *skip <= DEEPEST).then_some(Asked { skip: *skip, ..asked })
    }).collect();
    let mut found = ask(&state.db, words, asked, false).await;
    if clean_songs::only(&state.db, user).await {
        for shelf in found.iter_mut().filter_map(|found| found.shelf.as_mut()) { shelf.items.retain(|item| !item.is_explicit()); }
    }
    let mut here = HashMap::new();
    for Found { plugin, shelf, .. } in &found {
        let items = shelf.as_ref().map_or(&[][..], |shelf| &shelf.items);
        remember(&state.db, plugin, items).await?;
        here.extend(songs::here(&state.db, plugin, items).await?);
    }
    let mut rows = Vec::new();
    for kind in kinds {
        let lists = of_each(&found, kind).into_iter().map(|(plugin, items)| items.into_iter().map(|item| (plugin, item)).collect()).collect();
        rows.extend(in_turn(lists).into_iter().map(|(plugin, item)| row(plugin, item, &here)));
    }
    mixed::rows(state, user, &mut rows).await;
    let mut failed: Vec<&str> = found.iter().filter(|found| found.shelf.is_none()).map(|found| found.plugin.manifest.name.as_str()).collect();
    failed.dedup();
    let more: Vec<Mark> = found.iter().filter(|_| kinds.len() == 1).filter_map(|Found { plugin, catalog, skip, shelf }| {
        let next = skip + shelf.as_ref().filter(|shelf| catalog.skip && shelf.read > 0)?.read;
        (next <= DEEPEST).then(|| (plugin.id, catalog.id.clone(), next))
    }).collect();
    let mut answer = json!({"results": rows, "failed": failed});
    if !more.is_empty() { answer["next"] = json!(URL_SAFE_NO_PAD.encode(json!(more).to_string())); }
    Ok(answer)
}

/// Songs that imported lists can get from plugins.
pub(super) async fn songs(state: &State, words: &str) -> Vec<(Plugin, Option<Vec<Item>>)> {
    let asked = enabled(state).await.into_iter().filter(Plugin::supplies).flat_map(|plugin| {
        let catalogs: Vec<Catalog> = plugin.searches().filter(|catalog| catalog.kind == "song").cloned().collect();
        catalogs.into_iter().map(move |catalog| Asked { plugin: plugin.clone(), catalog, skip: 0 })
    }).collect();
    let found = ask(&state.db, words, asked, true).await;
    of_each(&found, "song").into_iter().map(|(plugin, items)| {
        let answered = !items.is_empty() || found.iter().all(|found| found.plugin.id != plugin.id || found.shelf.is_some());
        (plugin.clone(), answered.then(|| items.into_iter().cloned().collect()))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybody_has_a_turn() {
        assert_eq!(in_turn(vec![vec![1, 4, 6], vec![], vec![2], vec![3, 5]]), [1, 2, 3, 4, 5, 6]);
    }
}
