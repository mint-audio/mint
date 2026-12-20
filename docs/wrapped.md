# Mint Wrapped

A yearly listening recap: a story-style viewer, shareable slide images and a "Your Top Songs {year}" playlist.

- **Window:** listening from January 1 through November 15 (UTC). A play is a completed play or at least 30 seconds listened. Members with fewer than 10 plays get an `empty` report and nothing is delivered.
- **Schedule:** an hourly scheduler in `services/api-rs/src/wrapped.rs` builds missing reports from November 16 and delivers on December 2. The admin switch (Admin → Wrapped) turns the automatic yearly run off. Delivered reports are never overwritten.
- **Storage:** `wrapped_settings` and `wrapped_reports` (migration `0010_wrapped`); stats are precomputed JSON per member and year.
- **API:** `GET /api/wrapped` (member); `GET /api/admin/wrapped`, `POST /api/admin/wrapped/settings`, `POST /api/admin/wrapped/run` with `action` of `build`, `deliver` or `reset` and an optional `from`/`through` window for testing.
- **Sound:** each slide plays a crossfaded song from the member's own listening (top artist slide plays that artist's song, top song slide plays the #1 song, and so on) through `wrapped-sound.ts`; the regular player is paused while Wrapped is open, with a mute control.
- **Web:** `/app/wrapped` viewer (`wrapped.tsx`), slide model (`packages/client/src/wrapped.ts`, shared with the phone), canvas 1080×1920 export with Web Share and download fallback (`wrapped-share.ts`), admin tab `/app/manage?tab=wrapped`, Home banner once delivered.
- **Your listening:** `GET /api/music/recap?period=month|last|year` returns the same report for this month, last month or this year, with the top 50 songs as playable `items`; without `period` it picks the shortest one with enough songs. It is a card under Made for you on Home and the `recap` mix page on web and phone.
- **An artist:** `GET /api/music/recap/artist?name=` returns how often the member ever played an artist (`plays`) and their top songs as `items`. Artist pages show it from 10 plays; a tap plays those songs.
- **Phone:** `apps/mobile/src/features/discover/Wrapped.tsx` plays the slides without sound and shares text. Home shows the banner for two months after delivery, Your listening always.
- **Favourites:** songs and artists kept out of recommendations count as listening time but never as top songs, artists or albums.
