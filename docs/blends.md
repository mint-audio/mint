# Blends

A Blend is a shared taste playlist for 2–10 Mint users. A creator shares an invite link/code; accepting it joins you. The Blend merges everyone's listening habits into about 50 playable library tracks, shows a taste-match percent with a friendly label, the artists members share and which member each song came from, and rebuilds itself daily. Each member sees it in their library. There is no friends system.

Someone in a Blend can also invite a member by name: `POST /api/people/invites {kind:"blend",id,userId}`, as for Jams (see `docs/jams.md`).

## Rules

- A user can create one pending Blend at a time (`POST /api/blends` returns the existing pending one) and can be in any number of Blends. Joining by code is idempotent for members; the 11th member gets 409.
- A Blend is `pending` until a second member joins, then `active`. Pending Blends have no tracks or match. If members leave, the remaining ones keep an active Blend (a single member gets only their own picks and `matchPercent: null`); it is deleted when the last member leaves. When the creator leaves, the earliest-joined remaining member becomes creator.
- Any member can rename (60 chars) or refresh; only the creator rotates the code (the old code stops working). Names stay as set (`"<First>'s Blend"` by default).
- Only playable library tracks (same playability rule as Home/discovery) that no member has excluded, by song or by artist, are used. Uploads are left out because another member could not stream them.

## Algorithm (`services/api-rs/src/blends.rs`, pure and unit-tested)

1. **Per-member affinity** from the latest 5000 history rows and all likes. Per track: `(0.5·ln(1+plays) + Σ e^(-ageDays/30) + 2·liked) · (0.6 + 0.8·completionRate) · (1 − 0.7·skipRate)`, where a skip is an incomplete play under 30 s. Artist affinity is the sum over that artist's tracks (primary artist, as in album grouping). Each member's tracks and artists are scaled by their own maximum so heavy listeners never outweigh light ones.
2. **Match percent**: average pairwise cosine of the members' square-rooted artist vectors, then `round(100·√cos)`. Labels: 90+ Soulmates, 70+ In sync, 50+ Common ground, 25+ Opposites attract, otherwise Fresh territory.
3. **Mix of 50**, never an intersection:
   - *both* (`source: "both"`, up to 50%): tracks two or more members have real affinity for, `attributedTo` those members.
   - *member* (`"member"`, the remaining ~35%): each member's unique favorites, picked round-robin so shares differ by at most one track (a member with too few candidates simply contributes less). Songs by artists other members like get a small boost.
   - *discovery* (`"discovery"`, up to 15%): library tracks nobody has played by an artist at least two members share, at most one per artist, attributed to the members who like the artist.
   - Any artist appears at most 3 times; leftover slots are filled from the other pools.
4. **Interleaving** spreads the both/member/discovery lanes evenly and avoids the same artist back to back, so members' tracks alternate.
5. **Determinism**: ordering jitter (±15% of score) is seeded by `(blend id, UTC day)`, so a day's refresh is reproducible and the next day reshuffles.

`sharedArtists` (≤ 6) are the artists with the strongest overlap, with a library track's artwork as image; `memberTaste.topArtists` are each member's top 3.

## API (cookie session, same Origin/rate-limit rules as `/api/jams`)

| Endpoint | Notes |
| --- | --- |
| `POST /api/blends {}` | 201 `BlendView` (existing pending one if present); 10/min |
| `GET /api/blends` | `{blends: BlendSummary[]}`, most recently updated first; no refresh |
| `GET /api/blends/preview/{code}` | `{code,status,creator:{userId,name},memberCount}`; 404 unknown code, any signed-in user |
| `POST /api/blends/join {code}` | 200 `BlendView`; builds the mix immediately; 404 bad code, 409 full |
| `GET /api/blends/{id}` | `BlendView`; 404 non-member; rebuilds first if `refreshedAt` is older than 24 h |
| `POST /api/blends/{id}/refresh` | `BlendView`; 6/min |
| `POST /api/blends/{id}/leave` | `{ok:true}` |
| `POST /api/blends/{id}/rename {name}` | `BlendView` |
| `POST /api/blends/{id}/code {rotate:true}` | `BlendView`; creator only (403 otherwise) |

`BlendSummary` = `{id,name,status,memberCount,members:[{userId,name}],matchPercent|null,trackCount,artworkUrls[≤4],refreshedAt|null}`. `BlendView` adds `{code,creatorId,isCreator,matchLabel|null,sharedArtists:[{name,imageUrl|null}],memberTaste:[{userId,name,topArtists}],nextRefreshAt|null,tracks:[{trackId,title,artist,album|null,artworkUrl|null,durationSec|null,source,attributedTo:[userId]}]}`. `attributedTo` only lists current members.

## Data

Schema (in `services/bootstrap-rs/migrations/0000_init.sql`): `blends` (code, status, stored match/shared artists/member taste, `refreshed_at`), `blend_members` and `blend_tracks` (ordered, with `source` and `attributed_to`); a partial unique index allows one pending Blend per creator. Tests: `services/api-rs/src/blends_tests.rs` (pure mix/match/determinism logic; SQL paths need a live database).
