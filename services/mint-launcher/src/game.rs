//! The Blocks theme can wear the real game's pictures. They belong to the game's makers, so Mint comes without them:
//! this gathers the few it needs from the copy installed on this computer, for the people who sign in to this Mint.

use crate::paths::Home;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

const ROOT: &str = "assets/minecraft/textures/";
/// The same list as `apps/web/src/lib/game-pack.ts`.
const PICTURES: &[&str] = &[
    "gui/sprites/widget/button", "gui/sprites/widget/button_highlighted", "gui/sprites/widget/text_field", "gui/sprites/widget/slider_handle",
    "gui/sprites/container/slot", "gui/container/generic_54", "gui/sprites/hud/hotbar", "gui/sprites/hud/hotbar_selection",
    "gui/sprites/hud/experience_bar_background", "gui/sprites/hud/experience_bar_progress", "gui/sprites/hud/heart/container", "gui/sprites/hud/heart/full",
    "gui/title/minecraft", "gui/title/background/panorama_0", "gui/title/background/panorama_1", "gui/title/background/panorama_2", "gui/title/background/panorama_3",
    "item/compass_16", "item/diamond_sword", "item/nether_star",
    "block/grass_block_top", "block/grass_block_side", "block/grass_block_side_overlay", "block/jukebox_top", "block/jukebox_side", "entity/chest/normal",
];
const LARGEST: u64 = 16 * 1024 * 1024;

pub fn pack(home: &Home) -> PathBuf {
    home.data().join("looks/game.zip")
}

/// Where the launcher of the game keeps it: here, or on the Windows side of WSL.
fn installed() -> Option<PathBuf> {
    let windows = fs::read_dir("/mnt/c/Users").into_iter().flatten().flatten().map(|user| user.path().join("AppData/Roaming/.minecraft"));
    [crate::paths::home_dir().join(".minecraft"), crate::paths::home_dir().join("Library/Application Support/minecraft")]
        .into_iter()
        .chain(windows)
        .find(|folder| folder.join("versions").is_dir())
}

fn files(folder: &Path, extension: &str) -> Vec<(SystemTime, PathBuf)> {
    let mut found: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|end| end == extension))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)))
        .collect();
    found.sort();
    found
}

/// Brings the pack up to date with the setting: `auto`, the game's folder, or empty for none.
/// Returns what it did, or nothing when there was nothing to do.
pub fn refresh(home: &Home, setting: &str) -> Result<Option<String>> {
    let out = pack(home);
    let setting = setting.trim();
    if setting.is_empty() {
        if out.exists() {
            fs::remove_file(&out)?;
            return Ok(Some("Game textures removed".into()));
        }
        return Ok(None);
    }
    let game = if setting == "auto" { installed().context("the game isn't installed on this computer")? } else { PathBuf::from(setting) };
    let versions = fs::read_dir(game.join("versions")).with_context(|| format!("no game in {}", game.display()))?;
    let (changed, jar) = versions.flatten().flat_map(|version| files(&version.path(), "jar")).max().with_context(|| format!("no game version in {}", game.display()))?;
    if fs::metadata(&out).and_then(|file| file.modified()).is_ok_and(|made| made >= changed) {
        return Ok(None);
    }
    let pictures = gather(&game, &jar)?;
    if pictures.is_empty() {
        bail!("{} has none of the pictures", jar.display());
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in &pictures {
        zip.start_file(name.as_str(), zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
        zip.write_all(data)?;
    }
    fs::create_dir_all(out.parent().context("the pack has a folder")?)?;
    let fresh = out.with_extension("new");
    fs::write(&fresh, zip.finish()?.into_inner())?;
    fs::rename(&fresh, &out)?;
    Ok(Some(format!("{} game textures from {}", pictures.len(), jar.file_name().unwrap_or_default().to_string_lossy())))
}

fn gather(game: &Path, jar: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut archive = zip::ZipArchive::new(fs::File::open(jar)?)?;
    let mut found = BTreeMap::new();
    for picture in PICTURES {
        let name = format!("{ROOT}{picture}.png");
        let Ok(file) = archive.by_name(&name) else { continue };
        let mut data = Vec::new();
        file.take(LARGEST).read_to_end(&mut data)?;
        found.insert(name, data);
    }
    // The jar only holds stand-ins for the large pictures; the game keeps those apart, named by their hash. Of the
    // versions installed, the panorama with the most in it wins: some are nearly black.
    let large = files(&game.join("assets/indexes"), "json").into_iter().map(|(_, index)| indexed(game, &index)).max_by_key(|set| set.values().map(Vec::len).sum::<usize>());
    found.extend(large.unwrap_or_default());
    Ok(found)
}

fn indexed(game: &Path, index: &Path) -> BTreeMap<String, Vec<u8>> {
    let Some(list) = fs::read(index).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok()) else { return BTreeMap::new() };
    PICTURES
        .iter()
        .filter_map(|picture| {
            let hash = list["objects"][format!("minecraft/textures/{picture}.png")]["hash"].as_str().filter(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
            let data = fs::read(game.join("assets/objects").join(&hash[..2]).join(hash)).ok()?;
            Some((format!("{ROOT}{picture}.png"), data))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathers_from_an_installed_game_and_forgets_when_turned_off() {
        let root = std::env::temp_dir().join(format!("mint-game-{}", std::process::id()));
        let game = root.join("game");
        fs::create_dir_all(game.join("versions/1.0")).unwrap();
        fs::create_dir_all(game.join("assets/indexes")).unwrap();
        let mut jar = zip::ZipWriter::new(fs::File::create(game.join("versions/1.0/1.0.jar")).unwrap());
        for (name, data) in [("gui/sprites/widget/button", "stone"), ("gui/title/background/panorama_0", "stand-in"), ("block/secret", "not asked for")] {
            jar.start_file(format!("{ROOT}{name}.png"), zip::write::SimpleFileOptions::default()).unwrap();
            jar.write_all(data.as_bytes()).unwrap();
        }
        jar.finish().unwrap();
        for (index, hash, data) in [("1", "aa11111111111111111111111111111111111111", "dark"), ("2", "bb22222222222222222222222222222222222222", "a bright meadow")] {
            fs::write(game.join(format!("assets/indexes/{index}.json")), serde_json::json!({"objects": {"minecraft/textures/gui/title/background/panorama_0.png": {"hash": hash}}}).to_string()).unwrap();
            fs::create_dir_all(game.join("assets/objects").join(&hash[..2])).unwrap();
            fs::write(game.join("assets/objects").join(&hash[..2]).join(hash), data).unwrap();
        }
        let home = Home::resolve(Some(root.join("home")));
        assert!(refresh(&home, "").unwrap().is_none());
        assert!(refresh(&home, &root.join("nowhere").display().to_string()).is_err());
        let game = game.display().to_string();
        assert!(refresh(&home, &game).unwrap().unwrap().starts_with("2 game textures from 1.0.jar"));
        assert!(refresh(&home, &game).unwrap().is_none(), "nothing changed");
        let mut made = zip::ZipArchive::new(fs::File::open(pack(&home)).unwrap()).unwrap();
        let mut text = String::new();
        made.by_name(&format!("{ROOT}gui/title/background/panorama_0.png")).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "a bright meadow");
        assert!(refresh(&home, "").unwrap().is_some());
        assert!(!pack(&home).exists());
        fs::remove_dir_all(root).unwrap();
    }
}
