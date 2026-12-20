# Stations

Stations, mixtapes and charts are playlists that belong to the whole server. They live in PostgreSQL, so every app shows the same ones, and each listener can save them to Your Library.

Stations and charts find their songs through a plugin that has a whole catalog. Free music isn't one. Without it, Mint shows only stations that somebody saved. A chart that can't be loaded is shown as unavailable, not as empty.

## Where things are

| Part | File |
| --- | --- |
| Tables and the stations a new server starts with | `services/bootstrap-rs/migrations/0001_stations.sql` |
| Genres, moods and the columns that let a station fill itself | `services/bootstrap-rs/migrations/0003_station_lineups.sql` |
| Routes, song matching and the AI prompt | `services/api-rs/src/stations.rs` |
| The one station format and its checks | `services/api-rs/src/station_spec.rs` |
| Cover drawing, shared by web and mobile | `packages/client/src/stations.ts` |
| Web pages and the admin builder | `apps/web/src/browser/stations.tsx`, `stations-admin/` |
| Mobile pages | `apps/mobile/src/screens/StationScreen.tsx` |

## Songs

A station lists songs by title and artist. The server looks each one up once, at a gentle pace, and keeps the answer. Stations people open are looked up first. A provider failure leaves a song waiting; only a real "not found" marks it missing. A listener never sees songs or artists they blocked, except in charts. Listing a song never downloads it. Playing it does, through the same explicit request as any other song.

Genres and moods come with every install and fill themselves. Each has a lineup of artists; the server lists their best known songs, mixes them and refreshes the list every week. A failed refresh keeps the old songs. Changing a station's songs by hand clears its lineup, so it stops updating.

Charts have no stored songs. They read the live chart, and can be renamed, restyled or hidden, but not deleted. Every server starts with the global, United States and South Korea charts; charts for more countries come hidden, ready to publish under **Admin portal → More → Stations → Charts**.

## Where they show up

Search is a grid of station tiles, one group per shelf, charts included. Home has one short shelf: the stations a listener opened lately and those whose artists they play (more so at this time of day) first, then the administrator's order. Every station opens the same page as an album or playlist. Tiles show the first song's cover, or the station's own pattern until there is one.

## Building one

Open **Admin portal → More → Stations**.

- **New station** is the hand builder: name, shelf, songs, and a cover with its own colours, pattern and optional photo.
- Groups fold away. Ones that Mint updates by itself start closed.
- **Build with AI** copies a prompt made from what people play on this server. It holds combined song and artist counts, never names or email addresses. Paste the answer back, check the preview, and add it.

The server checks an answer strictly and saves all of it or none. A refusal lists each problem with its path, for example `stations[0].tracks[4].artist`, and **Copy problems for the AI** turns that into a follow-up message.

```json
{ "version": 1, "stations": [{
  "id": "neon-tide", "kind": "station", "title": "Neon Tide",
  "subtitle": "Synths after midnight", "description": "…", "category": "After dark",
  "cover": { "title": "Neon\nTide", "caption": "After dark", "paper": "#1b1b3a", "ink": "#f7f3ff", "accent": "#b14aed", "pattern": "waves" },
  "tracks": [{ "title": "Nightcall", "artist": "Kavinsky" }]
}] }
```

## Cover patterns

Patterns are drawn by `SHAPES` in `packages/client/src/stations.ts`, from circles and paths in a 300×300 box. To add one, give it a name in `COVER_PATTERNS`, draw it in `SHAPES`, and add the name to `PATTERNS` in `station_spec.rs`.
