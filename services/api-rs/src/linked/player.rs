//! What plays on a member's devices, and the buttons for it. Mint has to be open on one of them; there it is done, as when
//! somebody presses a button on another device (docs/devices.md).
use super::*;
use rand::seq::SliceRandom;
use std::{collections::HashSet, time::Instant};

/// How long Mint remembers that a plugin paused something.
const REMEMBERED: Duration = Duration::from_secs(12 * 3600);
/// Seconds that may lie between where the music was paused and where it stands, or somebody went on with it since.
const SAME_PLACE: f64 = 5.0;
/// A device with Mint open asks what to do every ten seconds. One that is quiet for so many milliseconds was closed, or is
/// about to be forgotten.
const QUIET: i64 = 15_000;
/// The longest list that is played.
const LONGEST: usize = 5_000;

/// Where a plugin paused the music.
pub(super) struct Paused { at: Instant, places: Vec<(Uuid, Option<Uuid>, f64)> }

/// A device with Mint open.
#[derive(Clone, Debug)]
struct Device { id: Uuid, name: String, quiet: bool, playing: bool, song: Option<Uuid>, time: f64, seconds: f64, queue: u64 }

impl Device {
    /// None for one that sleeps, or that only plays what another one of theirs does.
    fn read(device: &Value) -> Option<Self> {
        let state = &device["state"];
        if device["online"] != true || state["along"] == true { return None; }
        let playing = state["playing"] == true;
        let (time, seconds) = (state["time"].as_f64()?, state["duration"].as_f64().unwrap_or_default());
        // It has moved on since it said so.
        let since = device["lastSeenAt"].as_str().and_then(|at| at.parse::<DateTime<Utc>>().ok()).map_or(0, |at| (Utc::now() - at).num_milliseconds());
        let time = if playing && time < seconds { (time + since.max(0) as f64 / 1000.0).min(seconds) } else { time };
        let id = |value: &Value| value.as_str().and_then(|id| id.parse().ok());
        Some(Self { id: id(&device["id"])?, name: device["name"].as_str()?.to_owned(), quiet: since > QUIET, playing, song: id(&state["trackId"]), time, seconds, queue: state["queueLength"].as_u64().unwrap_or_default() })
    }

    fn stands_at(&self, song: Option<Uuid>, time: f64) -> bool { self.song == song && (self.time - time).abs() <= SAME_PLACE }
}

fn gone(device: &Device) -> Refusal { Refusal::later(format!("“{}” isn’t there any more", device.name)) }

impl Hand {
    /// Devices with Mint open: what plays comes first, then the one that was heard of last.
    async fn devices(&self) -> Result<Vec<Device>, Refusal> {
        let devices = self.api.get("/api/devices", &[]).await.map_err(refusal)?;
        let mut devices: Vec<Device> = devices.as_array().into_iter().flatten().filter_map(Device::read).collect();
        devices.sort_by_key(|device| (device.quiet, !device.playing));
        Ok(devices)
    }

    /// The device that plays, or else was used last.
    async fn device(&self) -> Result<Device, Refusal> {
        self.devices().await?.into_iter().next().ok_or_else(|| Refusal::later(format!("Mint isn’t open on any device of {}", self.name)))
    }

    async fn as_it_is_now(&self, device: &Device) -> Result<Device, Refusal> {
        let found = self.devices().await?.into_iter().find(|other| other.id == device.id);
        found.ok_or_else(|| gone(device))
    }

    /// Presses a button on a device and waits until it was done there.
    async fn press(&self, device: &Device, command: Value) -> Result<(), Refusal> {
        // Mint was closed there. That takes some seconds to notice, and may happen while this waits.
        let refusal = |error: ApiError| if error.status == 404 { gone(device) } else { refusal(error) };
        let mut told = self.api.post(&format!("/api/devices/{}/commands", device.id), command).await.map_err(refusal)?;
        let at = format!("/api/devices/commands/{}", told["id"].as_str().unwrap_or_default());
        // An answer comes within ten seconds, and a command is over after twenty.
        for _ in 0..4 {
            match told["status"].as_str() {
                Some("succeeded") => return Ok(()),
                Some("failed") => return Err(Refusal::later(format!("“{}” says: {}", device.name, told["error"].as_str().unwrap_or("It didn’t work").trim_end_matches('.')))),
                Some("pending" | "delivered") => told = self.api.get(&at, &[("wait", json!(1))]).await.map_err(refusal)?,
                _ => break,
            }
        }
        Err(Refusal::later(format!("“{}” didn’t answer in time", device.name)))
    }

    /// Starts what is on a device. A browser may refuse that to a page nobody has touched.
    async fn go_on(&self, device: &Device) -> Result<Device, Refusal> {
        self.press(device, json!({"action": "play"})).await?;
        let now = self.as_it_is_now(device).await?;
        if !now.playing { return Err(Refusal::later(format!("“{}” can’t start by itself yet. Press Play in Mint there once", device.name))); }
        Ok(now)
    }

    async fn in_private(&self) -> Result<bool, Refusal> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM music_preferences WHERE user_id=$1 AND private_session)").bind(self.user).fetch_one(&self.state.db).await.map_err(lost)
    }

    /// What is on a device. While the member is in a private session, only whether something plays.
    async fn shown(&self, device: &Device) -> Result<Value, Refusal> {
        if self.in_private().await? { return Ok(json!({"playing": device.playing})); }
        let mut shown = json!({"playing": device.playing, "device": device.name});
        let Some(song) = device.song else { return Ok(shown) };
        let sql = format!("SELECT t.title,t.artist,t.album FROM tracks t WHERE t.id=$1 AND {}", local_track::upload_access("$2"));
        let row: Option<(String, String, Option<String>)> = sqlx::query_as(&sql).bind(song).bind(self.user).fetch_optional(&self.state.db).await.map_err(lost)?;
        let Some((title, artist, album)) = row else { return Ok(shown) };
        for (key, value) in [("song", json!(song)), ("title", json!(title)), ("artist", json!(artist)), ("album", json!(album.unwrap_or_default())), ("link", json!(self.state.links.page(&format!("/app/song/{song}")))),
            ("position", json!(device.time.round() as i64)), ("seconds", json!(device.seconds.round() as i64))] { shown[key] = value; }
        Ok(shown)
    }

    /// Only some of it, for acts that change something.
    async fn told(&self, device: &Device, mut told: Value) -> Result<Value, Refusal> {
        let shown = self.shown(device).await?;
        for key in ["title", "artist", "device"] { if !shown[key].is_null() { told[key] = shown[key].clone(); } }
        Ok(told)
    }

    pub async fn now(&self) -> Result<Value, Refusal> {
        match self.devices().await?.first() { Some(device) => self.shown(device).await, None => Ok(json!({"playing": false})) }
    }

    pub async fn pause(&self) -> Result<Value, Refusal> {
        let playing: Vec<Device> = self.devices().await?.into_iter().filter(|device| device.playing).collect();
        let Some(first) = playing.first() else { return Ok(json!({"paused": false})) };
        let presses = futures_util::future::join_all(playing.iter().map(|device| self.press(device, json!({"action": "pause"})))).await;
        let ids: HashSet<Uuid> = playing.iter().zip(&presses).filter(|(_, press)| press.is_ok()).map(|(device, _)| device.id).collect();
        let open = self.devices().await?;
        // Where it really stopped.
        let stopped: Vec<&Device> = open.iter().filter(|device| ids.contains(&device.id) && !device.playing).collect();
        if !stopped.is_empty() {
            let mut all = self.paused();
            all.retain(|_, paused| paused.at.elapsed() < REMEMBERED);
            all.insert(self.user, Paused { at: Instant::now(), places: stopped.iter().map(|device| (device.id, device.song, device.time)).collect() });
        }
        // Where Mint was closed in the meantime, nothing plays any more.
        let why = playing.iter().zip(presses).filter(|(device, _)| open.iter().any(|other| other.id == device.id)).find_map(|(_, press)| press.err());
        if let Some(why) = why { return Err(why); }
        if ids.is_empty() { return Ok(json!({"paused": false})); }
        self.told(stopped.first().copied().unwrap_or(first), json!({"paused": true})).await
    }

    fn paused(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Paused>> { self.state.links.0.paused.lock().unwrap_or_else(|e| e.into_inner()) }

    pub async fn resume(&self, always: bool) -> Result<Value, Refusal> {
        let devices = self.devices().await?;
        if let Some(device) = devices.iter().find(|device| device.playing) {
            // They went on by themselves.
            self.paused().remove(&self.user);
            return self.told(device, json!({"playing": true})).await;
        }
        let places = self.paused().get(&self.user).filter(|paused| paused.at.elapsed() < REMEMBERED).map(|paused| paused.places.clone()).unwrap_or_default();
        let still: Vec<&Device> = devices.iter().filter(|device| places.iter().any(|(id, song, time)| *id == device.id && device.stands_at(*song, *time))).collect();
        let chosen = match still.first() {
            Some(device) => Some(*device),
            None if always => Some(devices.iter().find(|device| device.queue > 0).ok_or_else(|| Refusal::later(format!("Nothing is on any open device of {}", self.name)))?),
            None if !places.is_empty() && !places.iter().any(|(id, ..)| devices.iter().any(|device| device.id == *id)) => {
                return Err(Refusal::later("Mint isn’t open any more where the music was paused"));
            }
            None => None,
        };
        let Some(device) = chosen else {
            self.paused().remove(&self.user);
            return Ok(json!({"playing": false}));
        };
        let now = self.go_on(device).await?;
        for other in still.iter().filter(|other| other.id != device.id) { let _ = self.press(other, json!({"action": "play"})).await; }
        self.paused().remove(&self.user);
        self.told(&now, json!({"playing": true})).await
    }

    /// Plays songs on a device, from the first one on, or puts them behind what plays there.
    async fn put(&self, device: &Device, songs: &[Uuid], after: bool) -> Result<(), Refusal> {
        if after && device.queue > 0 {
            for song in songs { self.press(device, json!({"action": "queue-edit", "edit": {"action": "append", "trackId": song, "next": true}})).await?; }
            return Ok(());
        }
        self.press(device, json!({"action": "queue", "trackIds": songs, "currentIndex": 0})).await?;
        // A device keeps its place in a song that is on it already, even at its end. Only now: in a Jam it takes no songs
        // from here, and the others there would have heard the song from its beginning.
        if device.song == songs.first().copied() { self.press(device, json!({"action": "seek", "value": 0})).await?; }
        self.go_on(device).await?;
        self.paused().remove(&self.user);
        Ok(())
    }

    /// Where it was done.
    async fn play(&self, songs: &[Uuid], after: bool) -> Result<Device, Refusal> {
        let device = self.device().await?;
        let Err(why) = self.put(&device, songs, after).await else { return Ok(device) };
        if self.as_it_is_now(&device).await.is_ok() { return Err(why); }
        // They closed Mint there a moment ago. It may be open somewhere else.
        let other = self.device().await?;
        self.put(&other, songs, after).await?;
        Ok(other)
    }

    pub async fn song(&self, wanted: &str, after: bool) -> Result<Value, Refusal> {
        let songs = self.songs().await?;
        let song = songs.line(wanted).ok_or_else(|| Refusal::missing(format!("“{}” isn’t in Mint", wanted.trim())))?;
        let device = self.play(&[song.id], after).await?;
        Ok(json!({"song": song.id, "title": song.title, "artist": song.artist, "link": self.state.links.page(&format!("/app/song/{}", song.id)), "device": device.name}))
    }

    pub async fn playlist(&self, id: Uuid, shuffle: bool) -> Result<Value, Refusal> {
        // Says what is wrong with the playlist before what is wrong with the device.
        let list = self.api.get(&format!("/api/music/collections/{id}"), &[("page", json!(0))]).await.map_err(refusal)?;
        let what = playback_queue::Collection { kind: "playlist".into(), query: None, filters: None, id: Some(json!(id)), sort: None };
        let title = list["title"].as_str().unwrap_or_default();
        let mut songs = match playback_queue::songs_of(&self.state.db, self.user, &self.state.music_dir, self.state.acquired_dir.as_deref(), what).await {
            Ok(songs) if !songs.is_empty() => songs,
            // They can open it, so this can only mean that nothing in it is here as a file.
            Ok(_) => return Err(Refusal::refused(format!("“{title}” has no song that can be played"))),
            Err(why) if why.status == 400 => return Err(Refusal::refused(format!("“{title}” has no song that can be played"))),
            Err(why) => return Err(refusal(ApiError { status: why.status, message: why.message.into() })),
        };
        if shuffle { songs.shuffle(&mut OsRng); }
        songs.truncate(LONGEST);
        let device = self.play(&songs, false).await?;
        Ok(json!({"title": title, "songs": songs.len(), "link": self.state.links.page(&format!("/app/collection/{id}")), "device": device.name}))
    }
}
