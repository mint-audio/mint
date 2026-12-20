//! Compares the acquired folder with the songs that use it: a downloaded song whose file has gone
//! is fetched again, and files that a song no longer uses are deleted.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::Result;
use sqlx::PgPool;

use super::{database, db, valid_uuid, Worker};

/// Young files may belong to a download that is still being saved.
const SETTLED: Duration = Duration::from_secs(24 * 3600);
/// Songs queued again by one check; the next one takes the rest.
const BATCH: usize = 100;
/// More missing than this, and more than are present, means the drive is the problem.
const FEW: usize = 3;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tidied {
    pub queued: usize,
    pub deleted: usize,
}

/// The song a file was made for, from its `{song}-{token}.{extension}` name.
fn owner(name: &str) -> Option<(&str, &str)> {
    let (stem, extension) = name.split_once('.')?;
    let (song, token) = (stem.get(..36)?, stem.get(36..)?.strip_prefix('-')?);
    (valid_uuid(song) && valid_uuid(token)).then_some((song, extension))
}

/// Files nobody needs. One is only a leftover when its song plays from another file of the folder;
/// a file of a song Mint doesn't know may belong to a backup not yet restored.
fn leftovers<'a>(old: &'a [String], used: &HashSet<&str>, replaced: &HashSet<&str>) -> Vec<&'a str> {
    old.iter()
        .map(String::as_str)
        .filter(|name| {
            !used.contains(name)
                && owner(name).is_some_and(|(song, extension)| {
                    extension.ends_with("partial") || replaced.contains(song)
                })
        })
        .collect()
}

/// Whether so much is missing that the folder itself must be wrong, such as an unplugged drive.
fn wrong_folder(missing: usize, present: usize) -> bool {
    missing > FEW && missing > present
}

/// Whether `mint restore` is copying songs back right now: it names them `song.opus.partial`.
fn copying(names: &HashSet<String>, old: &[String]) -> bool {
    names.iter().any(|name| {
        name.strip_suffix(".partial").is_some_and(|name| name.contains('.')) && !old.contains(name)
    })
}

/// The names in `folder`, and those of them that haven't changed for [`SETTLED`].
fn listing(folder: &Path, settled: Duration) -> std::io::Result<(HashSet<String>, Vec<String>)> {
    use std::os::unix::fs::MetadataExt;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |now| now.as_secs() as i64);
    let (mut names, mut old) = (HashSet::new(), Vec::new());
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // Gone since it was listed, or not something Mint wrote.
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() && now.saturating_sub(meta.ctime()) >= settled.as_secs() as i64 {
            old.push(name.clone());
        }
        names.insert(name);
    }
    Ok((names, old))
}

impl Worker {
    pub async fn tidy(&self, pool: &PgPool) -> Result<Tidied> {
        self.tidy_settled(pool, SETTLED).await
    }

    /// [`Worker::tidy`] with another age, so a test needn't wait a day.
    #[doc(hidden)]
    pub async fn tidy_settled(&self, pool: &PgPool, settled: Duration) -> Result<Tidied> {
        let roots = self.roots.clone();
        let folder = roots.output().to_owned();
        // Listed before asking the database: a file saved in between is then neither missing
        // (it is looked for again below) nor old enough to delete.
        let Some((names, old)) = tokio::task::spawn_blocking(move || {
            roots
                .output_unchanged()
                .then(|| listing(roots.output(), settled))
        })
        .await?
        .transpose()?
        else {
            eprintln!("The music folder was replaced while Mint runs; its files are not checked");
            return Ok(Tidied::default());
        };
        let songs = database(db::acquired(pool)).await?;
        let videos = database(db::saved_videos(pool)).await?;
        let name_of = |path: &str| -> Option<String> {
            let path = Path::new(path);
            (path.parent() == Some(folder.as_path()))
                .then(|| path.file_name()?.to_str().map(str::to_owned))
                .flatten()
        };
        let mut used = HashMap::new();
        for (id, path) in songs
            .iter()
            .map(|song| (&song.id, &song.path))
            .chain(videos.iter().map(|(id, path)| (id, path)))
        {
            if let Some(name) = name_of(path) {
                used.insert(name, (id, path));
            }
        }
        let gone: Vec<_> = used
            .iter()
            .filter(|(name, _)| !names.contains(*name))
            .map(|(_, (_, path))| PathBuf::from(path))
            .collect();
        // A song may have been saved or moved since the folder was listed.
        let missing: HashSet<PathBuf> = tokio::task::spawn_blocking(move || {
            gone.into_iter()
                .filter(|path| {
                    std::fs::symlink_metadata(path)
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                })
                .collect()
        })
        .await?;
        if wrong_folder(missing.len(), used.len() - missing.len()) {
            eprintln!(
                "{} of {} downloaded files are missing. Is the music drive connected? Nothing was changed",
                missing.len(),
                used.len()
            );
            return Ok(Tidied::default());
        }

        let mut done = Tidied::default();
        // A song that plays from another file of this folder was given a new copy, whatever its
        // source: a better one, or a download again. Its older files are leftovers.
        let replaced: HashSet<&str> = songs
            .iter()
            .filter(|song| name_of(&song.path).is_some_and(|name| names.contains(&name)))
            .map(|song| song.id.as_str())
            .collect();
        let used: HashSet<&str> = used.keys().map(String::as_str).collect();
        for name in leftovers(&old, &used, &replaced) {
            if let Some(path) = folder.join(name).to_str() {
                self.roots.discard(path);
                done.deleted += 1;
            }
        }

        for (id, path) in &videos {
            if missing.contains(Path::new(path)) {
                database(db::forget_video(pool, id, path)).await?;
            }
        }
        if !missing.is_empty() && !copying(&names, &old) && self.has_room().await {
            for song in &songs {
                if song.again
                    && done.queued < BATCH
                    && missing.contains(Path::new(&song.path))
                    && database(db::fetch_again(pool, &song.id, &song.path)).await?
                {
                    self.publish(pool, &song.id).await;
                    done.queued += 1;
                }
            }
        }
        if done != Tidied::default() {
            eprintln!(
                "Music folder checked: {} missing songs queued again, {} unused files deleted",
                done.queued, done.deleted
            );
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = "00000000-0000-4000-8000-000000000001";
    const OTHER: &str = "00000000-0000-4000-8000-000000000002";
    const TOKEN: &str = "00000000-0000-4000-8000-00000000000a";

    #[test]
    fn only_replaced_files_and_broken_downloads_are_leftovers() {
        let file = |song: &str, ext: &str| format!("{song}-{TOKEN}.{ext}");
        let (stale, video, unknown) = (file(SONG, "opus"), file(SONG, "mp4"), file(OTHER, "opus"));
        let partial = file(OTHER, "partial");
        let old = [
            stale.clone(), video.clone(), unknown, partial.clone(), "playing.opus".into(),
            format!("{SONG}.opus"), "notes.txt".into(), "é".repeat(30),
        ];
        let replaced = HashSet::from([SONG]);
        assert_eq!(leftovers(&old, &HashSet::new(), &replaced), [&stale, &video, &partial]);
        assert_eq!(leftovers(&old, &HashSet::from([stale.as_str(), video.as_str()]), &replaced), [&partial]);
    }

    #[test]
    fn songs_being_copied_back_are_not_downloaded_again() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<HashSet<_>>();
        assert!(copying(&names(&["a.opus", "b.opus.partial"]), &[]));
        assert!(!copying(&names(&["a.opus", "b.partial"]), &[]));
        assert!(!copying(&names(&["b.opus.partial"]), &["b.opus.partial".into()]), "one left by a crash");
    }

    #[test]
    fn an_unplugged_drive_is_not_a_lost_library() {
        assert!(wrong_folder(400, 0) && wrong_folder(4, 3));
        assert!(!wrong_folder(1, 0) && !wrong_folder(40, 400));
    }
}
