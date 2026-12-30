//! What plugins with `link` hear. Whatever does something says so with `happened::note` while it does it, or with
//! `Links::tell` afterwards. It is told once it is really so, and one after the other, in the order in which it happened.
use super::*;
use apothecary_link::{Event, Person};

/// How often what is needed for an event is asked for, while the database doesn't answer.
const TRIES: u32 = 5;
/// How many songs of a list an event names.
const NAMED: i64 = 5;

tokio::task_local! {
    /// The call of a plugin that is being done.
    pub(super) static CAUSE: String;
}

/// Which call of a plugin this belongs to. It has to be asked for before the work goes to another task.
pub(crate) fn cause() -> Option<String> { CAUSE.try_with(Clone::clone).ok() }

/// Makes a change and keeps it, and then tells what was noted meanwhile. Nobody is told of a change that failed.
pub(crate) async fn watch<T, E>(links: Links, cause: Option<String>, change: impl Future<Output = Result<T, E>>) -> Result<T, E> {
    let (result, noted) = happened::noted(change).await;
    if result.is_ok() {
        for what in noted { links.tell_of(what, cause.clone()); }
    }
    result
}

pub(super) type Told = (Happened, Option<String>);

impl Links {
    /// Something happened, and it is kept. This never waits.
    pub(crate) fn tell(&self, what: Happened) { self.tell_of(what, cause()); }

    fn tell_of(&self, what: Happened, cause: Option<String>) {
        let Some((link, told)) = self.0.link.get().zip(self.0.told.get()) else { return };
        if link.wanted(what.event()) { let _ = told.send((what, cause)); }
    }
}

/// Puts events together and gives them to `link`, for as long as Mint runs.
pub(super) async fn run(state: State, link: Link, mut told: mpsc::UnboundedReceiver<Told>) {
    while let Some((what, cause)) = told.recv().await {
        for attempt in 1..=TRIES {
            match event(&state, &what).await {
                Ok(Some(event)) => link.emit(Event { cause: cause.clone(), ..event }),
                // It is gone again, or it is nobody's business.
                Ok(None) => {}
                Err(_) if attempt < TRIES => {
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    continue;
                }
                Err(_) => eprintln!("Mint's database didn't answer, so no plugin hears of one {}", what.event()),
            }
            break;
        }
    }
}

async fn event(state: &State, what: &Happened) -> sqlx::Result<Option<Event>> {
    let id = what.event();
    match what {
        Happened::Played { user, song, seconds, completed, at } => {
            let Some((who, event)) = heard(state, *user, *song, id, "listened to").await? else { return Ok(None) };
            Ok(Some(event.by(who).at(at.timestamp_millis()).data("seconds", *seconds).data("completed", *completed)))
        }
        Happened::Liked { user, song } => Ok(heard(state, *user, *song, id, "likes").await?.map(|(who, event)| event.by(who))),
        Happened::Made { user, playlist } => {
            let Some((who, list)) = persons_first(state, *user).await?.zip(List::find(state, *playlist).await?) else { return Ok(None) };
            let text = if list.about.is_empty() { list.size() } else { list.about.clone() };
            Ok(Some(list.event(id, format!("{} made the playlist “{}”", name(&who), list.title)).text(text).by(who).data("description", list.about.as_str()).data("public", list.public)))
        }
        Happened::Extended { user, playlist, songs } => {
            let Some((who, list)) = persons_first(state, *user).await?.zip(List::find(state, *playlist).await?) else { return Ok(None) };
            let others: Vec<Uuid> = sqlx::query_scalar(
                "SELECT u.id FROM (SELECT owner_id AS id,0 AS n FROM music_collections WHERE id=$1 UNION ALL SELECT user_id,1 FROM music_members WHERE collection_id=$1 AND accepted) m \
                 JOIN users u ON u.id=m.id AND u.status='active' WHERE u.id<>$2 ORDER BY m.n,u.id LIMIT 50",
            ).bind(playlist).bind(user).fetch_all(&state.db).await?;
            let names = named(state, &songs[..songs.len().min(NAMED as usize)]).await?;
            let title = format!("{} added {} to “{}”", name(&who), many(songs.len() as i64), list.title);
            Ok(Some(list.event(id, title).text(lines(&names)).by(who).people(people::persons(state, &others).await?)
                .data("added", songs.len()).data("names", names.join("\n")).data("public", list.public)))
        }
        Happened::Shared { user, playlist, with } => {
            let Some((who, list)) = persons_first(state, *user).await?.zip(List::find(state, *playlist).await?) else { return Ok(None) };
            let Some(guest) = persons_first(state, *with).await? else { return Ok(None) };
            Ok(Some(list.event(id, format!("{} shared the playlist “{}” with {}", name(&who), list.title, name(&guest))).text(list.size()).by(who).people(vec![guest])))
        }
        Happened::Released { artist, album } => release(state, id, artist, album).await,
        Happened::Mixed { user } => {
            let mix: Option<(String, Value)> = sqlx::query_as("SELECT w.week::text,w.songs FROM music_weekly_mixes w JOIN users u ON u.id=w.user_id AND u.status='active' WHERE w.user_id=$1 AND w.week IS NOT NULL")
                .bind(user).fetch_optional(&state.db).await?;
            let Some((week, songs)) = mix else { return Ok(None) };
            let songs = songs.as_array().map(Vec::as_slice).unwrap_or_default();
            let names: Vec<String> = songs.iter().take(NAMED as usize).map(|song| line(song["artist"].as_str().unwrap_or_default(), song["title"].as_str().unwrap_or_default())).collect();
            Ok(Some(Event::new(id, "New songs for this week are ready").text(lines(&names)).link(state.links.page("/app/discover/mixes?mode=weekly")).people(people::persons(state, &[*user]).await?)
                .item("mix", &week).data("week", week).data("songs", songs.len()).data("names", names.join("\n"))))
        }
        Happened::Joined { user } => {
            let Some(who) = persons_first(state, *user).await? else { return Ok(None) };
            let name = name(&who).to_owned();
            Ok(Some(Event::new(id, format!("{name} joined Mint")).link(state.links.page("/app/people")).by(who.clone()).people(vec![who]).item("member", user).data("member", user.to_string()).data("name", name)))
        }
        Happened::Asked { user } => {
            let asked: Option<(String, String, Option<String>)> = sqlx::query_as("SELECT name,email,request_note FROM users WHERE id=$1 AND status='pending'").bind(user).fetch_optional(&state.db).await?;
            let Some((name, address, note)) = asked else { return Ok(None) };
            let admins: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE role='admin' AND status='active' ORDER BY created_at,id LIMIT 50").fetch_all(&state.db).await?;
            let note = note.unwrap_or_default();
            Ok(Some(Event::new(id, format!("{name} asks for an account")).text(note.as_str()).link(state.links.page("/app/manage")).people(people::persons(state, &admins).await?)
                .item("request", user).data("name", name).data("address", address).data("note", note)))
        }
    }
}

/// What a member does with a song, if they let others know what they listen to. A file of their own stays theirs.
async fn heard(state: &State, user: Uuid, song: Uuid, id: &str, does: &str) -> sqlx::Result<Option<(Person, Event)>> {
    let row: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT t.title,t.artist,t.album FROM tracks t,users u WHERE t.id=$2 AND t.source IS DISTINCT FROM 'upload' AND u.id=$1 AND u.status='active' AND u.share_listening \
         AND NOT EXISTS (SELECT 1 FROM music_preferences p WHERE p.user_id=u.id AND p.private_session)",
    ).bind(user).bind(song).fetch_optional(&state.db).await?;
    let Some(((title, artist, album), who)) = row.zip(persons_first(state, user).await?) else { return Ok(None) };
    let album = album.unwrap_or_default();
    let text = [artist.as_str(), &album].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
    let event = Event::new(id, format!("{} {does} “{title}”", name(&who))).text(text).link(state.links.page(&format!("/app/song/{song}"))).item("song", song)
        .data("song", song.to_string()).data("title", title).data("artist", artist).data("album", album);
    Ok(Some((who, event)))
}

/// Something new by an artist. Somebody who also follows another artist of the same release hears of it only once.
async fn release(state: &State, id: &str, artist: &str, album: &str) -> sqlx::Result<Option<Event>> {
    type Row = (String, Option<String>, Option<String>, Option<String>, Vec<Uuid>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT r.title,r.release_type,r.year,(SELECT f.name FROM music_followed_artists f WHERE f.artist_id=r.artist_id ORDER BY f.created_at LIMIT 1), \
           ARRAY(SELECT f.user_id FROM music_followed_artists f JOIN users u ON u.id=f.user_id AND u.status='active' WHERE f.artist_id=r.artist_id \
             AND NOT EXISTS (SELECT 1 FROM artist_releases o JOIN music_followed_artists x ON x.artist_id=o.artist_id AND x.user_id=f.user_id \
               WHERE o.album_id=r.album_id AND o.artist_id<>r.artist_id AND (o.found_at,o.artist_id)<(r.found_at,r.artist_id)) ORDER BY f.created_at,f.user_id LIMIT 50) \
         FROM artist_releases r WHERE r.artist_id=$1 AND r.album_id=$2",
    ).bind(artist).bind(album).fetch_optional(&state.db).await?;
    let Some((title, kind, year, Some(by), followers)) = row else { return Ok(None) };
    if followers.is_empty() { return Ok(None); }
    let kind = match kind.as_deref() { Some("single") => "Single", Some("ep") => "EP", _ => "Album" };
    let year = year.unwrap_or_default();
    let text = [kind, &year].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
    Ok(Some(Event::new(id, format!("{by} released “{title}”")).text(text).link(state.links.page(&format!("/app/album/{album}"))).people(people::persons(state, &followers).await?)
        .item("album", album).data("album", album).data("title", title).data("artist", by).data("kind", kind).data("year", year)))
}

/// `songs` is none for a playlist that fills itself: what is in it is different every time somebody looks.
struct List { id: Uuid, title: String, about: String, public: bool, songs: Option<i64>, link: String }

impl List {
    async fn find(state: &State, id: Uuid) -> sqlx::Result<Option<Self>> {
        let row: Option<(String, String, bool, Option<i64>)> = sqlx::query_as(
            "SELECT c.title,c.description,c.on_profile AND NOT s.fills,CASE WHEN NOT s.fills THEN (SELECT count(*) FROM music_entries e WHERE e.collection_id=c.id) END \
             FROM music_collections c,LATERAL (SELECT COALESCE(c.rules,'null'::jsonb)<>'null'::jsonb AS fills) s WHERE c.id=$1",
        ).bind(id).fetch_optional(&state.db).await?;
        Ok(row.map(|(title, about, public, songs)| Self { id, title, about, public, songs, link: state.links.page(&format!("/app/collection/{id}")) }))
    }

    fn event(&self, id: &str, title: String) -> Event {
        let event = Event::new(id, title).link(&self.link).item("playlist", self.id).data("playlist", self.id.to_string()).data("title", self.title.as_str());
        match self.songs { Some(songs) => event.data("songs", songs), None => event }
    }

    fn size(&self) -> String { self.songs.map_or("A playlist that fills itself".into(), many) }
}

async fn persons_first(state: &State, user: Uuid) -> sqlx::Result<Option<Person>> { Ok(people::persons(state, &[user]).await?.pop()) }

fn name(who: &Person) -> &str { who.name.as_deref().unwrap_or("Somebody") }

fn many(songs: i64) -> String { if songs == 1 { "1 song".into() } else { format!("{songs} songs") } }

/// Files that somebody brought themselves are left out.
async fn named(state: &State, songs: &[Uuid]) -> sqlx::Result<Vec<String>> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT t.artist,t.title FROM unnest($1::uuid[]) WITH ORDINALITY AS x(id,n) JOIN tracks t ON t.id=x.id AND t.source IS DISTINCT FROM 'upload' ORDER BY x.n")
        .bind(songs).fetch_all(&state.db).await?;
    Ok(rows.into_iter().map(|(artist, title)| line(&artist, &title)).collect())
}

fn line(artist: &str, title: &str) -> String {
    let line = if artist.is_empty() { title.to_owned() } else { format!("{artist} – {title}") };
    line.replace(['\r', '\n'], " ").chars().take(200).collect()
}

fn lines(names: &[String]) -> String { names.iter().map(|name| format!("- {name}")).collect::<Vec<_>>().join("\n") }
