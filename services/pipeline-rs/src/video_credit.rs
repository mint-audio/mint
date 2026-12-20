//! Song and artist of an upload whose title names both, as on video sites.

/// Removes decorations like "(Official Video)" or "[Lyrics]" but keeps meaningful ones like "(feat. X)" or "(Remix)".
fn clean_title(title: &str) -> String {
    const NOISE: [&str; 9] = ["official", "lyric", "lyrics", "video", "audio", "visualizer", "music", "hd", "4k"];
    let (mut out, mut group, mut depth) = (String::new(), String::new(), 0u32);
    for ch in title.chars() {
        match ch {
            '(' | '[' => {
                depth += 1;
                group.push(ch);
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                group.push(ch);
                if depth == 0 {
                    let lower = group.to_lowercase();
                    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
                    let noisy = !words.is_empty() && words.iter().all(|w| NOISE.contains(w) || *w == "the" || *w == "full");
                    if !noisy {
                        out.push_str(&group);
                    }
                    group.clear();
                }
            }
            _ if depth > 0 => group.push(ch),
            _ => out.push(ch),
        }
    }
    out.push_str(&group);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Song and artist of an ordinary upload: "Artist - Song (Official Video)", or the channel's own name.
pub fn video_credit(title: &str, channel: &str) -> (String, Option<String>) {
    let cleaned = clean_title(title);
    match cleaned.split_once(" - ").or_else(|| cleaned.split_once(" – ")) {
        Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => (title.trim().to_owned(), Some(artist.trim().to_owned())),
        _ => {
            let owner = channel.trim_end_matches("VEVO").trim();
            (cleaned, (!owner.is_empty()).then(|| owner.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_lose_video_decorations_but_keep_credits() {
        assert_eq!(clean_title("Artist - Song (Official Video)"), "Artist - Song");
        assert_eq!(clean_title("Artist - Song [Official Lyric Video] (HD)"), "Artist - Song");
        assert_eq!(clean_title("Artist - Song (feat. Guest) (Remix)"), "Artist - Song (feat. Guest) (Remix)");
    }

    #[test]
    fn an_upload_names_its_artist_or_its_channel_does() {
        assert_eq!(video_credit("Artist - Song (Official Music Video)", "ArtistVEVO"), ("Song".into(), Some("Artist".into())));
        assert_eq!(video_credit("Song [Lyrics]", "ArtistVEVO"), ("Song".into(), Some("Artist".into())));
        assert_eq!(video_credit("Song", " "), ("Song".into(), None));
    }
}
