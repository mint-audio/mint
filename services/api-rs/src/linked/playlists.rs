//! A member's playlists, and lists of songs that somebody wrote elsewhere.
use super::*;
use song_names::Songs;
use std::collections::HashSet;

/// Lines of one list. What a playlist takes at a time is more.
const LINES: usize = 500;
/// How often adding is tried again when somebody else changed the playlist in this moment.
const TRIES: u32 = 4;

impl Hand {
    /// The songs this member can play. Of several copies the one they like is meant.
    pub(super) async fn songs(&self) -> Result<Songs, Refusal> {
        let liked: Vec<Uuid> = sqlx::query_scalar("SELECT track_id FROM music_likes WHERE user_id=$1").bind(self.user).fetch_all(&self.state.db).await.map_err(lost)?;
        Songs::of(&self.state.db, self.user, "(t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)", liked.into_iter().collect()).await.map_err(lost)
    }

    /// The songs of a list, each once, and the lines that Mint has no song for.
    async fn read(&self, list: &str) -> Result<(Vec<Uuid>, Vec<String>), Refusal> {
        let lines: Vec<&str> = list.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        if lines.is_empty() { return Ok(Default::default()); }
        if lines.len() > LINES { return Err(Refusal::wrong(format!("The list has {} songs. Mint takes at most {LINES} at a time", lines.len()))); }
        let (songs, mut found, mut missing) = (self.songs().await?, Vec::new(), Vec::new());
        let mut room = ROOM / 2;
        for line in lines {
            match songs.line(line) {
                Some(song) if found.contains(&song.id) => {}
                Some(song) => found.push(song.id),
                None => {
                    let line: String = line.chars().take(200).collect();
                    // Always fewer than were sent, but written as JSON they can be longer.
                    let Some(left) = room.checked_sub(json!(line).to_string().len() + 1) else { continue };
                    room = left;
                    missing.push(line);
                }
            }
        }
        Ok((found, missing))
    }

    pub async fn playlists(&self) -> Result<Value, Refusal> {
        let all = self.api.get("/api/music/collections", &[]).await.map_err(refusal)?;
        let mut all: Vec<&Value> = all["collections"].as_array().into_iter().flatten().collect();
        // As text these times are in their order too.
        all.sort_by_key(|list| std::cmp::Reverse(list["updatedAt"].as_str().unwrap_or_default().to_owned()));
        let mut room = ROOM;
        let items: Vec<Value> = all.into_iter().map(|list| {
            let about: String = list["description"].as_str().unwrap_or_default().chars().take(200).collect();
            let text = if about.is_empty() && list["role"] != "owner" { "Shared with them".to_owned() } else { about };
            let mut item = json!({"id": list["id"], "title": list["title"], "link": self.state.links.page(&format!("/app/collection/{}", list["id"].as_str().unwrap_or_default()))});
            if !text.is_empty() { item["text"] = text.into(); }
            item
        }).take_while(|item| room.checked_sub(item.to_string().len() + 1).map(|left| room = left).is_some()).collect();
        Ok(json!({"items": items}))
    }

    pub async fn create(&self, call: &Call) -> Result<Value, Refusal> {
        let title = cut(call.text("title").unwrap_or_default().trim(), 200);
        let (songs, missing) = self.read(call.text("songs").unwrap_or_default()).await?;
        let about = cut(call.text("description").unwrap_or_default().trim(), 2000);
        let made = self.api.post("/api/music/collections", json!({"title": title, "description": about, "trackIds": songs, "skipMissing": true, "shown": !call.on("private")})).await.map_err(refusal)?;
        let id = made["id"].as_str().unwrap_or_default();
        Ok(json!({"playlist": id, "title": title, "link": self.state.links.page(&format!("/app/collection/{id}")), "added": songs.len(), "missing": missing}))
    }

    /// Songs that are in it already aren't added once more.
    pub async fn add(&self, id: Uuid, list: &str) -> Result<Value, Refusal> {
        let (path, mut read) = (format!("/api/music/collections/{id}"), None);
        for attempt in 1.. {
            let now = self.api.get(&path, &[("page", json!(0))]).await.map_err(refusal)?;
            if now["role"] == "viewer" { return Err(Refusal::refused(format!("{} can listen to “{}”, but not change it", self.name, now["title"].as_str().unwrap_or_default()))); }
            let (songs, missing) = match &read { Some(read) => read, None => read.insert(self.read(list).await?) };
            let there: HashSet<Uuid> = sqlx::query_scalar("SELECT track_id FROM music_entries WHERE collection_id=$1").bind(id).fetch_all(&self.state.db).await.map_err(lost)?.into_iter().collect();
            let new: Vec<&Uuid> = songs.iter().filter(|song| !there.contains(song)).collect();
            if !new.is_empty() {
                let change = json!({"action": "append", "revision": now["revision"], "trackIds": new, "skipMissing": true});
                match self.api.send(Method::PATCH, &path, &[], Some(change)).await {
                    Err(why) if why.status == 409 && attempt < TRIES => continue,
                    other => other.map_err(refusal)?,
                };
            }
            return Ok(json!({"playlist": id, "title": now["title"], "link": self.state.links.page(&format!("/app/collection/{id}")), "added": new.len(), "missing": missing}));
        }
        Err(Refusal::later("Somebody else is changing this playlist"))
    }
}

/// Mint counts letters as browsers do.
fn cut(text: &str, most: usize) -> String {
    let mut left = most;
    text.chars().take_while(|c| left.checked_sub(c.len_utf16()).map(|rest| left = rest).is_some()).collect()
}
