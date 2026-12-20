//! A plugin as one of several sources of the same song: what it has, and the file itself.
use super::*;
use crate::sources::{Heard, Hit};
use mint_pipeline_index::acquisition::{choose::{self, Highest}, offers::{same_or_single, same_or_single_any_print, Found, Wanted}, suppliers::Supplied};
use mint_plugin::{catalog::{Quality, Stream, MAX_AUDIO}, download::{Progress, ProgressFn}};
use std::path::Path as Folder;
use tokio::io::AsyncWriteExt;

/// The plugins that can send the files of songs, whoever asked for them.
pub(crate) async fn all(state: &State) -> Vec<Plugin> { enabled(state).await.into_iter().filter(Plugin::supplies).collect() }

impl Plugin {
    pub(crate) fn key(&self) -> &str { &self.key }
    pub(crate) fn name(&self) -> &str { &self.manifest.name }

    /// Where the audio of a song is right now. Asked anew every time: these addresses often work for only a few minutes.
    pub(super) async fn stream(&self, song: &str) -> Result<Stream, Trouble> {
        let address = catalog::address(&self.place.url, &["stream", "song", song], &[]).ok_or_else(|| Trouble::new("It has an address that Mint can’t use."))?;
        catalog::first_stream(&self.place.url, &web::answer(&self.place, address).await?).ok_or_else(|| Trouble::new("It has no audio for this song."))
    }

    /// Whether it has the very recording, and how good. `song` is its own id, where that is known: the song itself, or
    /// one that a link says is the same.
    pub(crate) async fn offer(&self, db: &PgPool, wanted: &Wanted, song: Option<&str>, highest: Highest) -> Heard {
        if let Some(song) = song {
            let mut single = false;
            if wanted.source != self.key {
                let data: Option<Value> = sqlx::query_scalar("SELECT data FROM plugin_items WHERE id=$1").bind(self.id("song", song)).fetch_optional(db).await.ok().flatten();
                let Some(item) = data.and_then(|data| serde_json::from_value::<Item>(data).ok()) else { return Heard::No };
                // As the link was made: also a remaster of the recording.
                let Some((_, alone)) = found(&item, item.explicit).and_then(|found| same_or_single_any_print(&wanted.song, wanted.explicit, &found)) else { return Heard::No };
                single = alone;
            }
            return match self.stream(song).await {
                Ok(stream) => Heard::Yes(Hit { item: song.to_owned(), seconds: wanted.song.duration_ms.unwrap_or_default() / 1000, quality: stream.quality.unwrap_or_default(), single }),
                Err(Trouble::Missing) => Heard::No,
                Err(Trouble::Broken(_)) => Heard::Failed,
            };
        }
        let words = format!("{} {}", wanted.song.artists.first().map_or("", |name| name), wanted.song.title);
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let (mut found, mut answered) = (Vec::new(), false);
        for catalog in self.searches().filter(|catalog| catalog.kind == "song") {
            let Ok(shelf) = self.list(db, catalog, Some(&words), 0).await else { continue };
            answered = true;
            found.extend(shelf.items);
        }
        let Some((item, single)) = best(wanted, found, highest, None) else { return if answered { Heard::No } else { Heard::Failed } };
        let quality = match item.quality {
            Some(quality) => quality,
            None => match self.stream(&item.id).await {
                Ok(stream) => stream.quality.unwrap_or_default(),
                Err(Trouble::Missing) => return Heard::No,
                Err(Trouble::Broken(_)) => return Heard::Failed,
            },
        };
        Heard::Yes(Hit { item: item.id, seconds: item.duration.unwrap_or_default(), quality, single })
    }

    /// The file of one song, or at least its first `most` bytes, under no name in `folder`.
    pub(crate) async fn file(&self, song: &str, folder: &Folder, most: Option<u64>, told: &ProgressFn) -> Result<Supplied, String> {
        let work = async {
            let disk = |_| Trouble::new("Mint couldn’t save the song.");
            let begun = tokio::time::Instant::now();
            let mut answer = web::song(&self.place, self.stream(song).await?.url).await?;
            let file = crate::sources::nameless(folder).map_err(|_| Trouble::new("Mint couldn’t save the song."))?;
            let mut out = tokio::fs::File::from_std(file.try_clone().map_err(disk)?);
            let (bytes, start) = pour(&mut answer, &mut out, most, begun, told).await?;
            Ok(Supplied { file, bytes, start_ms: start.as_millis() as u64, fetch_ms: (begun.elapsed() - start).as_millis() as u64 })
        };
        work.await.map_err(|trouble: Trouble| trouble.text().to_owned())
    }
}

/// How surely something a source found is the wanted recording, and whether only if the song has a single version (see
/// `same_or_single`). What a plugin doesn't say is unknown, except for `same`, the very upload that was asked for.
pub(crate) fn fits(wanted: &Wanted, item: &Item, same: bool) -> Option<(f64, bool)> {
    let explicit = item.explicit.or(if same { wanted.explicit } else { None });
    same_or_single(&wanted.song, wanted.explicit, &found(item, explicit)?)
}

fn found(item: &Item, explicit: Option<bool>) -> Option<Found<'_>> {
    Some(Found { title: &item.name, artist: item.artist.as_deref()?, album: item.album.as_deref(), seconds: item.duration?, isrc: item.isrc.as_deref(), explicit })
}

/// The best copy of the wanted recording among what one source found, and whether it is one only for a song with a
/// single version; a sure one comes first. `exact` is the id that was asked for.
pub(crate) fn best(wanted: &Wanted, found: Vec<Item>, highest: Highest, exact: Option<&str>) -> Option<(Item, bool)> {
    let worth = |item: &Item| choose::worth(item.quality.as_ref().unwrap_or(&Quality::default()), item.duration.unwrap_or_default(), highest);
    found.into_iter().filter_map(|item| Some((worth(&item), fits(wanted, &item, exact == Some(item.id.as_str()))?, item)))
        .max_by(|(one, (a, single), _), (other, (b, alone), _)| alone.cmp(single).then(one.cmp(other)).then(a.total_cmp(b))).map(|(_, (_, single), item)| (item, single))
}

/// Writes a song to a file and returns its size and how long after `begun` its first bytes came.
pub(super) async fn pour(answer: &mut web::Song, file: &mut tokio::fs::File, most: Option<u64>, begun: tokio::time::Instant, told: &ProgressFn) -> Result<(u64, Duration), Trouble> {
    let disk = |_| Trouble::new("Mint couldn’t save the song.");
    let total = answer.size();
    if total.is_some_and(|size| size > MAX_AUDIO) { return Err(Trouble::new("The song is too large.")); }
    let (mut downloaded, mut start) = (0u64, None);
    while let Some(chunk) = answer.chunk().await? {
        start.get_or_insert_with(|| begun.elapsed());
        downloaded += chunk.len() as u64;
        if downloaded > MAX_AUDIO { return Err(Trouble::new("The song is too large.")); }
        file.write_all(&chunk).await.map_err(disk)?;
        told(Progress { downloaded, total });
        if most.is_some_and(|most| downloaded >= most) { break; }
    }
    file.flush().await.map_err(disk)?;
    Ok((downloaded, start.unwrap_or_else(|| begun.elapsed())))
}

/// What a volunteer's plugin found, read like any plugin's own list so that nothing odd gets in. Volunteers' programs
/// say `false` also when their plugin says nothing, so only `true` counts.
pub(crate) fn read_offers(offers: &[Value]) -> Vec<Item> {
    let metas: Vec<Value> = offers.iter().take(5).map(|offer| json!({"id": offer["item"], "type": "song", "name": offer["title"], "artist": offer["artist"], "album": offer["album"],
        "duration": offer["seconds"], "isrc": offer["isrc"], "explicit": (offer["explicit"] == true).then_some(true), "quality": offer["quality"]})).collect();
    catalog::shelf(&catalog::home(), json!({"metas": metas}).to_string().as_bytes(), "song").items
}

/// A plugin's song that Mint has or fetches, as something to compare.
pub(crate) async fn wanted(state: &State, track: Uuid) -> Option<(Plugin, Item, Wanted)> {
    // What the plugin doesn't say may be either, unless it has to stay clean.
    let (id, explicit): (String, Option<bool>) = sqlx::query_as(
        "SELECT substring(catalog_song_key from 8),CASE WHEN explicit THEN true WHEN EXISTS(SELECT 1 FROM user_tracks m JOIN users u ON u.id=m.user_id WHERE m.track_id=t.id AND u.clean_only) THEN false END \
         FROM tracks t WHERE id=$1 AND catalog_song_key LIKE 'plugin:%'",
    ).bind(track).fetch_optional(&state.db).await.ok()??;
    let (plugin, item) = stored(state, &id).await.ok()??;
    let wanted = Wanted {
        track: track.to_string(), source: plugin.key.clone(), item: item.id.clone(), quality: item.quality.clone().unwrap_or_default(), explicit: explicit.or(item.explicit),
        song: mint_pipeline_index::acquisition::import_resolution::ImportMetadata {
            title: item.name.clone(), artists: mint_pipeline_index::acquisition::import_resolution::credited(item.artist.as_deref().unwrap_or_default()),
            album: item.album.clone(), duration_ms: item.duration.and_then(|seconds| seconds.checked_mul(1000)), isrc: item.isrc.clone(),
        },
    };
    Some((plugin, item, wanted))
}

/// Writes down which source sent a song's file, as the song's origin: its "From" line, and what memberships may sell, go
/// by that source and not by whoever describes the song. `source` stays in it for that. A plugin adds what it says about
/// the song's license; any other source says nothing, so its songs count as unlicensed. `item` is the song's id at the
/// source. `own`: the file came from where the song was asked from, so the song says what it says itself again, if
/// another source's file was there before.
pub(crate) async fn sent(state: &State, track: &str, source: &str, worker: Option<&str>, name: &str, item: Option<&str>, own: bool) {
    let db = &state.db;
    if own {
        // Most songs never had another source's file: those cost one quick look.
        let other: Option<bool> = sqlx::query_scalar("SELECT coalesce(origin ? 'source',false) FROM tracks WHERE id=$1::uuid").bind(track).fetch_optional(db).await.ok().flatten();
        if other != Some(true) { return; }
        let _ = sqlx::query("UPDATE tracks SET origin=$2 WHERE id=$1::uuid AND origin ? 'source'").bind(track).bind(own_origin(state, track).await).execute(db).await;
        return;
    }
    let plugin = match worker { None => all(state).await.into_iter().find(|plugin| plugin.key == source), Some(_) => None };
    let mut origin = json!({"from": name});
    if let Some(plugin) = plugin {
        let data: Option<Value> = match item {
            Some(item) => sqlx::query_scalar("SELECT data FROM plugin_items WHERE id=$1 AND plugin_id=$2").bind(plugin.id("song", item)).bind(plugin.id).fetch_optional(db).await.ok().flatten(),
            None => None,
        };
        origin = match data.and_then(|data| serde_json::from_value::<Item>(data).ok()) { Some(item) => plugin.origin(&item), None => json!({"from": plugin.manifest.name}) };
    }
    origin["source"] = json!(source);
    let _ = sqlx::query("UPDATE tracks SET origin=$2 WHERE id=$1::uuid").bind(track).bind(origin).execute(db).await;
}

/// What a plugin's song says about where it is from; None for any other song.
async fn own_origin(state: &State, track: &str) -> Option<Value> {
    let (plugin, data): (Uuid, Value) = sqlx::query_as(
        "SELECT i.plugin_id,i.data FROM tracks t JOIN plugin_items i ON i.id=substring(t.catalog_song_key from 8) WHERE t.id=$1::uuid AND t.catalog_song_key LIKE 'plugin:%'",
    ).bind(track).fetch_optional(&state.db).await.ok()??;
    let plugin = all(state).await.into_iter().find(|one| one.id == plugin)?;
    Some(plugin.origin(&serde_json::from_value::<Item>(data).ok()?))
}

/// Whether the plugin says that a song is lossless or how large it is; `Quality::default` says nothing.
pub(crate) fn says(quality: &Quality) -> bool { *quality != Quality::default() }
