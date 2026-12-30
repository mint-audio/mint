//! The `link` of a `plugin.json`: what a plugin hears of what happens in Mint, and does in it for a member. It is the
//! part of the plugin system that all Apothecary apps have alike (`services/link-rs`). Here is what Mint has to offer
//! there, once for everybody who needs it: the launcher tells people what they agree to, and the server does it
//! (`services/api-rs/src/linked`). `docs/link-plugins.md` has the same in tables.

use apothecary_link::{Act, Field, FieldKind, Happening};
pub use apothecary_link::{Asks, Offers, DOES, LINK};

/// How Mint calls itself to plugins and other apps.
pub const APP: &str = "mint";
pub const NAME: &str = "Mint";

/// Everything that can happen in Mint and be done in it, as far as plugins are concerned.
pub fn offers() -> Offers {
    let song = |event: Happening| event.with("song", "The song’s id").with("title", "Title").with("artist", "Artist").with("album", "Album");
    let playlist = |event: Happening| event.with("playlist", "The playlist’s id").with("title", "Its name").with("songs", "How many songs it has");
    let which = || Field::from("playlist", "Playlist", "playlist.list");
    let songs = "One a line, as “Artist – Title”. Only songs that are in Mint already are taken.";
    Offers {
        events: vec![
            song(Happening::new("song.played", "Somebody listened to a song"))
                .about("At least half of it, or four minutes. Only from members who share what they listen to, and never in a private session.")
                .with("seconds", "How long they listened")
                .with("completed", "Whether they heard it to the end"),
            song(Happening::new("song.liked", "Somebody liked a song")).about("Only from members who share what they listen to, and never in a private session."),
            playlist(Happening::new("playlist.created", "Somebody made a playlist"))
                .about("Not for playlists that an import brings over or that Mint makes by itself.")
                .with("description", "What it is about")
                .with("public", "Whether every member can open it"),
            playlist(Happening::new("playlist.shared", "Somebody was invited to a playlist")).about("The people are those who were invited."),
            playlist(Happening::new("playlist.extended", "Somebody added songs to a playlist"))
                .about("The people are the others who have this playlist.")
                .with("added", "How many songs were added")
                .with("names", "The first of them, one a line")
                .with("public", "Whether every member can open it"),
            Happening::new("release.appeared", "An artist released something new")
                .about("Of artists that members follow. The people are those who follow the artist.")
                .with("album", "The release’s id")
                .with("title", "Title")
                .with("artist", "Artist")
                .with("kind", "Album, single or EP")
                .with("year", "Year"),
            Happening::new("mix.ready", "New songs for the week are ready")
                .about("“New for you”, every Monday. The person is the one it was made for.")
                .with("week", "The Monday it was made for")
                .with("songs", "How many songs there are")
                .with("names", "The first of them, one a line"),
            Happening::new("member.joined", "Somebody joined").about("Their account can be used from now on.").with("member", "The member’s id").with("name", "Name"),
            Happening::new("member.asked", "Somebody asked for an account")
                .about("An administrator can let them in under Manage. The people are the administrators.")
                .with("name", "The name they gave")
                .with("address", "The email address they gave, which nobody has checked")
                .with("note", "What they wrote with it"),
        ],
        acts: vec![
            Act::new("player.now", "See what is playing")
                .about("On the device that plays, or was used last. In a private session it only says that something plays.")
                .for_person()
                .reads()
                .gives("playing", "Whether music plays now")
                .gives("song", "The song’s id")
                .gives("title", "Title")
                .gives("artist", "Artist")
                .gives("album", "Album")
                .gives("link", "The song in Mint")
                .gives("device", "The device")
                .gives("position", "Seconds since the song began")
                .gives("seconds", "How long the song is"),
            Act::new("player.pause", "Pause the music")
                .about("Such as when a meeting begins. It is no mistake if nothing plays.")
                .for_person()
                .gives("paused", "Whether something played and is paused now")
                .gives("title", "The song it stopped in")
                .gives("artist", "Artist")
                .gives("device", "The device"),
            Act::new("player.resume", "Go on with the music")
                .about("It only goes on where a plugin paused it, so that a meeting that ends never starts music that wasn’t playing.")
                .for_person()
                .field(Field::new(FieldKind::Switch, "always", "Also if no plugin paused it").optional().usually(false))
                .gives("playing", "Whether music plays now")
                .gives("title", "The song")
                .gives("artist", "Artist")
                .gives("device", "The device"),
            Act::new("song.play", "Play a song")
                .about("On the device that plays, or was used last. Mint has to be open there.")
                .for_person()
                .field(Field::text("song", "Song").help("As “Artist – Title”, or only the title."))
                .field(Field::new(FieldKind::Switch, "queue", "After the song that plays now").optional().usually(false))
                .gives("song", "The song’s id")
                .gives("title", "Title")
                .gives("artist", "Artist")
                .gives("link", "The song in Mint")
                .gives("device", "The device"),
            Act::new("playlist.list", "List playlists").about("Their own and those they share, the newest first.").for_person().reads(),
            Act::new("playlist.play", "Play a playlist")
                .about("On the device that plays, or was used last. Mint has to be open there.")
                .for_person()
                .field(which())
                .field(Field::new(FieldKind::Switch, "shuffle", "In random order").optional().usually(false))
                .gives("title", "The playlist’s name")
                .gives("songs", "How many songs")
                .gives("link", "The playlist in Mint")
                .gives("device", "The device"),
            Act::new("playlist.create", "Make a playlist")
                .for_person()
                .field(Field::text("title", "Name"))
                .field(Field::long("songs", "Songs").optional().help(songs))
                .field(Field::text("description", "What it is about").optional())
                .field(Field::new(FieldKind::Switch, "private", "Only for them and people they invite").optional().usually(false))
                .gives("playlist", "The playlist’s id")
                .gives("title", "Its name")
                .gives("link", "The playlist in Mint")
                .gives("added", "How many of the songs are in it")
                .gives("missing", "The lines whose song isn’t in Mint"),
            Act::new("playlist.add", "Add songs to a playlist")
                .for_person()
                .field(which())
                .field(Field::long("songs", "Songs").help(songs))
                .gives("playlist", "The playlist’s id")
                .gives("title", "Its name")
                .gives("link", "The playlist in Mint")
                .gives("added", "How many of the songs were added")
                .gives("missing", "The lines whose song isn’t in Mint"),
        ],
    }
}

/// What people read before they agree.
pub fn sentences(asks: &Asks) -> Vec<String> {
    asks.sentences(NAME, &offers())
}

/// What the new version wants that the old one didn't.
pub fn beyond(old: Option<&Asks>, new: Option<&Asks>) -> Vec<String> {
    new.map(|new| new.beyond(old.unwrap_or(&Asks::default()))).unwrap_or_default()
}

/// What people read before they agree to a new version that wants more: only what is new.
pub fn more(old: Option<&Asks>, new: Option<&Asks>) -> Vec<String> {
    let mut asks = Asks { version: LINK, ..Asks::default() };
    for wanted in beyond(old, new) {
        match wanted.split_once(':') {
            Some(("hears", name)) => asks.hears.push(name.to_owned()),
            Some((_, name)) => asks.acts.push(name.to_owned()),
            None => {}
        }
    }
    sentences(&asks)
}

/// Why this Mint can't take part in it, if so.
pub fn obstacle(asks: &Asks) -> Option<String> {
    (asks.version > LINK).then(|| format!("needs a newer Mint (link {})", asks.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(hears: &[&str], acts: &[&str]) -> Asks {
        let all = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Asks { version: LINK, hears: all(hears), acts: all(acts) }
    }

    #[test]
    fn what_mint_offers_makes_sense() {
        offers().check().unwrap();
    }

    #[test]
    fn people_read_what_it_means() {
        let read = sentences(&asks(&["mix.*", "member.joined"], &["player.pause"]));
        assert_eq!(read[0], "Hears when: new songs for the week are ready, somebody joined. With names and email addresses.");
        assert!(read.len() == 2 && read[1].starts_with("Can: pause the music, also in the name of members"), "{read:?}");
        assert_eq!(sentences(&asks(&["*"], &["*"])).len(), 2);
    }

    #[test]
    fn more_than_before_is_noticed() {
        let (old, new) = (asks(&["song.*"], &[]), asks(&["song.played", "member.joined"], &["player.pause"]));
        assert_eq!(beyond(Some(&old), Some(&new)), ["hears:member.joined", "acts:player.pause"]);
        assert_eq!(beyond(None, Some(&old)), ["hears:song.*"]);
        let read = more(Some(&old), Some(&new));
        assert!(read.len() == 2 && read[0] == "Hears when: somebody joined. With names and email addresses." && read[1].starts_with("Can: pause the music, "), "{read:?}");
        assert!(more(Some(&new), Some(&new)).is_empty() && more(Some(&old), None).is_empty());
        assert!(beyond(Some(&new), None).is_empty() && beyond(Some(&new), Some(&new)).is_empty());
        assert!(obstacle(&old).is_none() && obstacle(&Asks { version: LINK + 1, ..old }).unwrap().contains("a newer Mint"));
    }

    /// The tables are written by hand, so that each line says something.
    #[test]
    fn the_guide_names_everything() {
        let guide = include_str!("../../../docs/link-plugins.md");
        let offers = offers();
        for event in &offers.events {
            let line = guide.lines().find(|line| line.starts_with(&format!("| `{}`", event.id))).unwrap_or_else(|| panic!("{} is missing", event.id));
            for given in &event.data {
                assert!(line.contains(&format!("`{}`", given.id)), "{}: {}", event.id, given.id);
            }
        }
        for act in &offers.acts {
            let line = guide.lines().find(|line| line.starts_with(&format!("| `{}`", act.id))).unwrap_or_else(|| panic!("{} is missing", act.id));
            for id in act.fields.iter().map(|field| &field.id).chain(act.gives.iter().map(|given| &given.id)) {
                assert!(line.contains(&format!("`{id}`")), "{}: {id}", act.id);
            }
        }
    }
}
