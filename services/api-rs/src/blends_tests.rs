use super::*;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn stat(member: usize, track: u128, artist: &str, plays: f64, liked: bool) -> Stat {
    Stat {
        member,
        track: id(track),
        artist_key: artist.to_lowercase(),
        artist: artist.to_owned(),
        plays,
        completes: plays,
        skips: 0.0,
        recency: plays * 0.8,
        liked,
        playable: true,
    }
}

/// Two members: ten shared tracks by two shared artists, plus 40 unique tracks each by many artists.
fn two_members() -> Vec<Stat> {
    let mut stats = Vec::new();
    for t in 0..10u128 {
        let artist = if t < 5 { "Shared One" } else { "Shared Two" };
        stats.push(stat(0, t, artist, 8.0, true));
        stats.push(stat(1, t, artist, 6.0, false));
    }
    for t in 0..40u128 {
        stats.push(stat(0, 100 + t, &format!("Alice Band {}", t / 2), 5.0, t % 3 == 0));
        stats.push(stat(1, 200 + t, &format!("Bob Band {}", t / 2), 5.0, t % 3 == 0));
    }
    stats
}

fn unheard(from: u128, count: u128, artist: &str) -> Vec<Unheard> {
    (0..count)
        .map(|i| Unheard { track: id(from + i), artist_key: artist.to_lowercase() })
        .collect()
}

#[test]
fn affinity_rewards_recency_likes_and_completion_but_punishes_skips() {
    let base = stat(0, 1, "A", 4.0, false);
    assert!(track_affinity(&Stat { liked: true, ..base.clone() }) > track_affinity(&base));
    assert!(track_affinity(&Stat { recency: 4.0, ..base.clone() }) > track_affinity(&Stat { recency: 0.1, ..base.clone() }));
    let skipped = Stat { completes: 0.0, skips: 4.0, ..base.clone() };
    assert!(track_affinity(&skipped) < track_affinity(&base) / 2.0);
    assert!(track_affinity(&Stat { plays: 0.0, completes: 0.0, recency: 0.0, liked: true, ..base }) > 0.0);
}

#[test]
fn match_percent_tracks_artist_overlap() {
    let same: Vec<Stat> = (0..2)
        .flat_map(|m| (0..6).map(move |t| stat(m, t, &format!("Artist {t}"), 5.0, false)))
        .collect();
    assert_eq!(match_percent(&Taste::build(&same, 2)), Some(100));

    let apart: Vec<Stat> = (0..2)
        .flat_map(|m| (0..6).map(move |t| stat(m, 10 * m as u128 + t, &format!("Artist {m}-{t}"), 5.0, false)))
        .collect();
    assert_eq!(match_percent(&Taste::build(&apart, 2)), Some(0));

    let partial = match_percent(&Taste::build(&two_members(), 2)).unwrap();
    assert!((10..90).contains(&partial), "{partial}");
    assert_eq!(match_percent(&Taste::build(&same, 1)), None);
    assert_eq!(match_percent(&Taste::build(&[], 2)), Some(0));
}

#[test]
fn match_labels_cover_the_range() {
    assert_eq!(match_label(100), "Soulmates");
    assert_eq!(match_label(75), "In sync");
    assert_eq!(match_label(55), "Common ground");
    assert_eq!(match_label(30), "Opposites attract");
    assert_eq!(match_label(0), "Fresh territory");
}

#[test]
fn heavy_listeners_do_not_outweigh_light_ones() {
    let mut stats = two_members();
    for s in stats.iter_mut().filter(|s| s.member == 0) {
        s.plays *= 50.0;
        s.completes *= 50.0;
        s.recency *= 50.0;
    }
    let taste = Taste::build(&stats, 2);
    for member in &taste.track {
        assert!(member.values().all(|v| *v <= 1.0));
        assert!(member.values().any(|v| (*v - 1.0).abs() < 1e-9));
    }
    let (heavy, light) = (match_percent(&taste).unwrap(), match_percent(&Taste::build(&two_members(), 2)).unwrap());
    assert!(heavy.abs_diff(light) <= 3, "{heavy} vs {light}");
}

#[test]
fn shared_artists_need_two_members() {
    let taste = Taste::build(&two_members(), 2);
    let shared: Vec<String> = taste.shared_artists().into_iter().map(|(k, _)| k).collect();
    assert_eq!(shared.len(), 2);
    assert!(shared.contains(&"shared one".to_owned()) && shared.contains(&"shared two".to_owned()));
    assert_eq!(taste.top_artists(0, 3).len(), 3);
    assert!(taste.representative.contains_key("shared one"));
}

#[test]
fn mix_is_a_blend_not_an_intersection() {
    let taste = Taste::build(&two_members(), 2);
    let extra = unheard(1000, 12, "Shared One");
    let picks = select(&taste, &extra, 7, 50);
    assert_eq!(picks.len(), 50);
    let count = |s: Source| picks.iter().filter(|p| p.source == s).count();
    let (mut alice, mut bob) = (0usize, 0usize);
    for p in picks.iter().filter(|p| p.source == Source::Member) {
        match p.members.as_slice() {
            [0] => alice += 1,
            [1] => bob += 1,
            other => panic!("member pick attributed to {other:?}"),
        }
    }
    // Ten shared tracks exist but each artist is capped at three, one slot going to a discovery.
    assert_eq!(count(Source::Both), 2 * ARTIST_CAP - 1);
    assert!(alice.abs_diff(bob) <= 1 && alice >= 10, "alice {alice} bob {bob}");
    assert!(count(Source::Discovery) == 1 && count(Source::Discovery) <= 8);
    for p in picks.iter().filter(|p| p.source == Source::Discovery) {
        assert_eq!(p.artist_key, "shared one");
        assert_eq!(p.members, vec![0, 1]);
    }
}

#[test]
fn artists_are_capped_and_never_repeat_back_to_back() {
    let mut stats = Vec::new();
    for t in 0..30u128 {
        stats.push(stat(0, t, "Alice Favorite", 9.0, true));
        stats.push(stat(1, 100 + t, "Bob Favorite", 9.0, true));
    }
    for t in 0..20u128 {
        stats.push(stat(0, 200 + t, &format!("A{t}"), 3.0, false));
        stats.push(stat(1, 300 + t, &format!("B{t}"), 3.0, false));
    }
    let picks = select(&Taste::build(&stats, 2), &[], 1, 50);
    let mut per_artist: HashMap<&str, usize> = HashMap::new();
    for p in &picks {
        *per_artist.entry(&p.artist_key).or_default() += 1;
    }
    assert!(per_artist.values().all(|n| *n <= ARTIST_CAP));
    assert!(picks.windows(2).all(|w| w[0].artist_key != w[1].artist_key));
    let unique: HashSet<Uuid> = picks.iter().map(|p| p.track).collect();
    assert_eq!(unique.len(), picks.len());
}

#[test]
fn members_alternate_through_the_list() {
    let picks = select(&Taste::build(&two_members(), 2), &[], 3, 50);
    let singles: Vec<usize> = picks
        .iter()
        .filter(|p| p.source == Source::Member)
        .map(|p| p.members[0])
        .collect();
    let mut longest = 1;
    let mut run = 1;
    for pair in singles.windows(2) {
        run = if pair[0] == pair[1] { run + 1 } else { 1 };
        longest = longest.max(run);
    }
    assert!(longest <= 2, "runs of one member's tracks: {longest}");
    // The first third already features both members.
    let head: HashSet<usize> = picks[..picks.len() / 3]
        .iter()
        .filter(|p| p.source == Source::Member)
        .map(|p| p.members[0])
        .collect();
    assert_eq!(head.len(), 2);
}

#[test]
fn selection_is_deterministic_per_seed_and_varies_by_day() {
    let taste = Taste::build(&two_members(), 2);
    let extra = unheard(1000, 12, "Shared Two");
    let blend = id(99);
    let day = seed_for(blend, 20_000);
    let order = |seed| select(&taste, &extra, seed, 50).into_iter().map(|p| p.track).collect::<Vec<_>>();
    assert_eq!(order(day), order(day));
    assert_ne!(order(day), order(seed_for(blend, 20_001)));
    assert_ne!(seed_for(blend, 20_000), seed_for(id(100), 20_000));
    assert!((0.0..1.0).contains(&jitter(day, id(5))));
}

#[test]
fn only_playable_tracks_are_picked_and_unheard_ones_must_be_new() {
    let mut stats = two_members();
    for s in stats.iter_mut().filter(|s| s.track == id(0) || s.track == id(100)) {
        s.playable = false;
    }
    let taste = Taste::build(&stats, 2);
    let mut extra = unheard(1000, 3, "Shared One");
    extra.push(Unheard { track: id(1), artist_key: "shared one".into() });
    extra.push(Unheard { track: id(1001), artist_key: "nobody".into() });
    let picks = select(&taste, &extra, 5, 50);
    assert!(picks.iter().all(|p| p.track != id(0) && p.track != id(100)));
    let discovery: Vec<Uuid> = picks.iter().filter(|p| p.source == Source::Discovery).map(|p| p.track).collect();
    assert!(!discovery.contains(&id(1)), "already-heard tracks are not discoveries");
    assert!(discovery.iter().all(|t| *t != id(1001)), "only shared artists feed discovery");
}

#[test]
fn small_or_solo_blends_degrade_gracefully() {
    let solo: Vec<Stat> = (0..8).map(|t| stat(0, t, &format!("Solo {t}"), 4.0, false)).collect();
    let picks = select(&Taste::build(&solo, 1), &[], 2, 50);
    assert_eq!(picks.len(), 8);
    assert!(picks.iter().all(|p| p.source == Source::Member && p.members == vec![0]));
    assert!(select(&Taste::build(&[], 2), &[], 2, 50).is_empty());
    assert!(select(&Taste::build(&[], 0), &[], 2, 50).is_empty());
}

#[test]
fn many_members_share_the_unique_slots_evenly() {
    let mut stats = Vec::new();
    for m in 0..5usize {
        for t in 0..30u128 {
            stats.push(stat(m, 1000 * (m as u128 + 1) + t, &format!("M{m} Artist {t}"), 4.0, false));
        }
    }
    let picks = select(&Taste::build(&stats, 5), &[], 11, 50);
    assert_eq!(picks.len(), 50);
    let mut per = [0usize; 5];
    for p in &picks {
        per[p.members[0]] += 1;
    }
    assert!(per.iter().max().unwrap() - per.iter().min().unwrap() <= 1, "{per:?}");
}

#[test]
fn codes_names_and_staleness() {
    let code = new_code(CODE_LEN);
    assert_eq!(normalize_code(&code.to_lowercase()), Some(code.clone()));
    assert_eq!(normalize_code(&format!("{}-{}", &code[..4], &code[4..])), Some(code));
    assert_eq!(normalize_code("short"), None);
    assert_eq!(normalize_code("OOOOOOOO"), None);
    assert_eq!(clean_name("  Road trip  ").as_deref(), Some("Road trip"));
    assert_eq!(clean_name("   "), None);
    assert_eq!(clean_name(&"x".repeat(61)), None);
    assert_eq!(default_name("Ada Lovelace"), "Ada's Blend");
    let now = Utc::now();
    assert!(is_stale(None, now));
    assert!(!is_stale(Some(now - chrono::Duration::hours(23)), now));
    assert!(is_stale(Some(now - chrono::Duration::hours(24)), now));
}

#[tokio::test]
async fn one_members_block_keeps_a_song_out_of_the_mix() -> anyhow::Result<()> {
    use crate::analysis_read::tests::{isolated_database, state};
    let (scratch, _postgres, pool) = isolated_database().await?;
    let state = state(pool.clone(), &scratch.0);
    let members = [id(1), id(2)];
    for member in members {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,'Fixture','unused','active')")
            .bind(member).bind(format!("{member}@example.test")).execute(&pool).await?;
    }
    for (track, artist) in [(id(10), "Alpha, Guest"), (id(11), "Beta")] {
        let path = scratch.0.join("acquired").join(format!("{track}.mp3"));
        sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path,duration_sec,ready_at) VALUES($1,'Song',$2,'ready',$3,60,now())")
            .bind(track).bind(artist).bind(path.to_string_lossy().into_owned()).execute(&pool).await?;
        sqlx::query("INSERT INTO music_likes(user_id,track_id) SELECT unnest($1::uuid[]),$2")
            .bind(members).bind(track).execute(&pool).await?;
    }
    let mut conn = pool.acquire().await?;
    let mut taste = async || {
        let mut rows: Vec<_> = gather(&mut conn, &state, &members, Utc::now()).await.map_err(|_| "gather").unwrap()
            .into_iter().map(|stat| (stat.member, stat.track, stat.playable)).collect();
        rows.sort();
        rows
    };
    assert_eq!(taste().await, [(0, id(10), true), (0, id(11), true), (1, id(10), true), (1, id(11), true)]);
    sqlx::query("INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,'alpha')").bind(id(2)).execute(&pool).await?;
    assert_eq!(taste().await, [(0, id(10), false), (0, id(11), true), (1, id(11), true)]);
    Ok(())
}
