//! What happens in Mint that other apps can hear of, with a plugin that connects them (`linked`). Whatever does something
//! notes it here within its transaction, and it is told once that is kept.
use chrono::{DateTime, Utc};
use std::{cell::RefCell, future::Future};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub enum Happened {
    Played { user: Uuid, song: Uuid, seconds: i32, completed: bool, at: DateTime<Utc> },
    Liked { user: Uuid, song: Uuid },
    Made { user: Uuid, playlist: Uuid },
    Extended { user: Uuid, playlist: Uuid, songs: Vec<Uuid> },
    Shared { user: Uuid, playlist: Uuid, with: Uuid },
    Released { artist: String, album: String },
    Mixed { user: Uuid },
    Joined { user: Uuid },
    Asked { user: Uuid },
}

impl Happened {
    /// Its name in `mint_sources::link`.
    pub fn event(&self) -> &'static str {
        match self {
            Self::Played { .. } => "song.played",
            Self::Liked { .. } => "song.liked",
            Self::Made { .. } => "playlist.created",
            Self::Extended { .. } => "playlist.extended",
            Self::Shared { .. } => "playlist.shared",
            Self::Released { .. } => "release.appeared",
            Self::Mixed { .. } => "mix.ready",
            Self::Joined { .. } => "member.joined",
            Self::Asked { .. } => "member.asked",
        }
    }
}

tokio::task_local! {
    /// What the change does that is being made.
    static NOTED: RefCell<Vec<Happened>>;
}

/// Says what a change does, before it is certain that it stays. Only what runs within `noted` is heard.
pub fn note(what: Happened) { let _ = NOTED.try_with(|noted| add(&mut noted.borrow_mut(), what)); }

/// Songs that a new playlist is made with belong to making it, and those that are added in several steps to one addition.
fn add(noted: &mut Vec<Happened>, what: Happened) {
    if let Happened::Extended { playlist, songs, .. } = &what {
        for before in noted.iter_mut() {
            match before {
                Happened::Made { playlist: made, .. } if made == playlist => return,
                Happened::Extended { playlist: other, songs: all, .. } if other == playlist => {
                    all.extend(songs);
                    return;
                }
                _ => {}
            }
        }
    }
    noted.push(what);
}

/// Does something, and gives back what was noted meanwhile.
pub async fn noted<T>(work: impl Future<Output = T>) -> (T, Vec<Happened>) {
    NOTED.scope(RefCell::default(), async { (work.await, NOTED.with(RefCell::take)) }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_belongs_together_is_told_together() {
        let (user, one, two) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let more = |playlist, song| Happened::Extended { user, playlist, songs: vec![Uuid::from_u128(song)] };
        let mut noted = Vec::new();
        for what in [Happened::Made { user, playlist: one }, more(one, 7), more(two, 8), more(two, 9)] { add(&mut noted, what); }
        assert_eq!(noted, [Happened::Made { user, playlist: one }, Happened::Extended { user, playlist: two, songs: vec![Uuid::from_u128(8), Uuid::from_u128(9)] }]);
    }
}
