//! Which source a song is taken from when several have it. Nothing here asks anybody or keeps
//! anything: offers go in, and the order to try them in comes out, with a sentence for people.
//! All offers have to be the same recording; `import_match` decides that before.

use mint_plugin::{catalog::Quality, download::effective_bitrate};

/// Starts this close together, in milliseconds, count as equally quick.
const STEP: u32 = 500;
/// "Balanced" waits this much longer than the quickest needs, for something better.
const PATIENCE: u32 = 2_000;
/// For a source that has never sent anything yet.
const USUAL_START: u32 = 3_000;
/// Saved songs that a source's figures need before they prove anything.
const PROOF: u32 = 3;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    /// Good quality that also starts quickly.
    #[default]
    Balanced,
    Best,
    Fastest,
    /// The order that somebody put the sources in.
    Order,
}

impl Mode {
    /// As the database and the apps write it.
    pub fn named(name: &str) -> Option<Self> {
        [Self::Balanced, Self::Best, Self::Fastest, Self::Order].into_iter().find(|mode| mode.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Best => "best",
            Self::Fastest => "fastest",
            Self::Order => "order",
        }
    }
}

/// The best that is worth its space on the disk.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Highest {
    Compressed,
    /// Lossless, as on a CD.
    #[default]
    Cd,
    Any,
}

impl Highest {
    pub fn named(name: &str) -> Option<Self> {
        [Self::Compressed, Self::Cd, Self::Any].into_iter().find(|highest| highest.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Compressed => "compressed",
            Self::Cd => "cd",
            Self::Any => "any",
        }
    }
}

/// How good something sounds, in steps that a listener may notice.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Level {
    Unknown,
    Basic,
    Good,
    VeryGood,
    Lossless,
    /// Lossless with more than a CD holds.
    Studio,
}

impl Level {
    fn words(self) -> &'static str {
        match self {
            Self::Unknown => "quality unknown",
            Self::Basic => "basic quality",
            Self::Good => "good quality",
            Self::VeryGood => "very good quality",
            Self::Lossless => "lossless",
            Self::Studio => "studio quality",
        }
    }
}

/// How one source, or one volunteer with it, did lately.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Past {
    /// Until the song could play, in milliseconds. Mint plays a song once it has the whole file, so the
    /// time that a file of this size takes belongs to it.
    pub start_ms: Option<u32>,
    pub tried: u32,
    pub saved: u32,
    /// How many of the saved were worse than announced.
    pub overstated: u32,
    /// How many of the saved were lossless, and their usual bitrate.
    pub lossless: u32,
    pub kbits: Option<u32>,
}

impl Past {
    fn reliable(&self) -> bool {
        self.tried < 5 || self.saved.saturating_mul(2) >= self.tried
    }

    /// Whether its files are usually as good as it says.
    pub fn honest(&self) -> bool {
        self.overstated < 3 || self.overstated.saturating_mul(5) < self.saved
    }

    /// What its files have shown, once there are enough of them.
    pub fn shown(&self, seconds: i32) -> Option<Level> {
        let usual = Quality { lossless: Some(self.lossless.saturating_mul(2) > self.saved), bitrate: self.kbits, ..Quality::default() };
        (self.saved >= PROOF).then(|| level(&usual, seconds))
    }

    /// The most that one of its offers can count for in [`best_proven`], before it is asked: what its files have shown
    /// for a source that said too much before, else whatever it says, within the limit and never more than lossless
    /// (see [`Offer::proven`]). Very good at most for one that said too much often. Unknown when its downloads mostly fail.
    pub fn ceiling(&self, highest: Highest) -> Level {
        if !self.reliable() {
            return Level::Unknown;
        }
        let top = top(highest).min(Level::Lossless);
        let most = if self.overstated > 0 { self.shown(200).unwrap_or(Level::Unknown).min(top) } else { top };
        if self.honest() { most } else { most.min(Level::VeryGood) }
    }
}

/// A song that a source has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    /// The plugin's key, such as `program:demo`, or `lidarr`.
    pub source: String,
    /// What people call it.
    pub name: String,
    /// Whose computer would fetch it. None for this server.
    pub volunteer: Option<String>,
    /// The source's own id of the song.
    pub item: String,
    pub seconds: i32,
    pub quality: Quality,
    pub past: Past,
    /// The very song that somebody picked.
    pub asked: bool,
}

impl Offer {
    /// What to expect, which is less than it says from a source that promised too much before.
    pub fn level(&self) -> Level {
        let level = level(&self.quality, self.seconds);
        if self.past.honest() { level } else { level.min(Level::VeryGood) }
    }

    fn start(&self) -> u32 {
        self.past.start_ms.unwrap_or(USUAL_START)
    }

    /// What can be counted on, and whether the source's own files proved it. A source that said too much before has only
    /// what its files have shown; one that doesn't say counts at that too. A claim its files haven't shown counts for
    /// lossless at most: more than a CD holds can be made up from a CD, and no file can tell. One that said too much
    /// often counts for very good at most.
    pub fn proven(&self) -> (Level, bool) {
        let (said, shown) = (level(&self.quality, self.seconds), self.past.shown(self.seconds));
        let (level, proven) = match shown {
            None if said == Level::Unknown || self.past.overstated > 0 => (Level::Unknown, false),
            Some(shown) if said == Level::Unknown => (shown, true),
            Some(shown) if self.past.overstated > 0 => (shown.min(said), true),
            Some(shown) if shown >= said => (said, true),
            _ => (said.min(Level::Lossless), false),
        };
        if self.past.honest() { (level, proven) } else { (level.min(Level::VeryGood), proven) }
    }

    /// What it was taken for, to compare the file with once it came: what it said, or for one that doesn't say, what
    /// its files have shown. So a quiet source that sends a fake loses its standing too.
    pub fn said(&self) -> Quality {
        if level(&self.quality, self.seconds) != Level::Unknown {
            return self.quality.clone();
        }
        let lossy = |kbits| Quality { codec: Some("aac".into()), lossless: Some(false), bitrate: Some(kbits), ..Quality::default() };
        let lossless = |rate, bits| Quality { codec: Some("flac".into()), lossless: Some(true), sample_rate: Some(rate), bit_depth: Some(bits), ..Quality::default() };
        match self.proven().0 {
            Level::Unknown => Quality::default(),
            Level::Basic => lossy(96),
            Level::Good => lossy(128),
            Level::VeryGood => lossy(256),
            Level::Lossless => lossless(44_100, 16),
            Level::Studio => lossless(96_000, 24),
        }
    }

    /// Whether it was caught saying more than its files were, and still says more than they showed: nothing it offers
    /// is taken for what it says. One whose files are usually lossless isn't, whatever it says of their depth.
    pub fn caught(&self) -> bool {
        let proven = self.proven().0;
        (self.past.overstated > 0 || !self.past.honest()) && proven < Level::Lossless && level(&self.quality, self.seconds) > proven
    }

    /// What people call it, and whether it is somebody else’s computer.
    pub fn label(&self) -> String {
        match self.volunteer {
            Some(_) => format!("{} on a volunteer’s computer", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub mode: Mode,
    pub highest: Highest,
    /// Sources by key, the favorite first. Those not named come after them.
    pub order: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// Places in the list of offers: the first is taken, the others follow when it fails.
    pub order: Vec<usize>,
    /// A better one to fetch once the song plays, where the choice was made for speed.
    pub later: Option<usize>,
    /// Why, for people.
    pub reason: String,
}

/// Bits per second on one scale for all codecs that leave something out.
fn richness(quality: &Quality, seconds: i32) -> Option<u64> {
    let bits = match (quality.bitrate, quality.bytes) {
        (Some(kbits), _) => u64::from(kbits) * 1000,
        (None, Some(bytes)) if seconds > 0 => bytes.saturating_mul(8) / u64::from(seconds.unsigned_abs()),
        _ => return None,
    };
    let codec = quality.codec.as_deref().unwrap_or_default();
    // MP3 needs about a quarter more than AAC for the same sound.
    Some(if codec == "mp3" { bits.saturating_mul(4) / 5 } else { effective_bitrate(codec, bits) })
}

/// A file in a lossless format that was compressed before, such as an MP3 made into FLAC: its size says nothing.
fn remade(quality: &Quality) -> bool {
    quality.lossless == Some(false) && matches!(quality.codec.as_deref(), Some("flac" | "alac" | "wavpack" | "ape" | "tta" | "pcm" | "truehd"))
}

pub fn level(quality: &Quality, seconds: i32) -> Level {
    if remade(quality) {
        return Level::Unknown;
    }
    if quality.lossless == Some(true) {
        // Less than a CD holds, such as an MP3 made into a FLAC at 32 kHz, which no check can catch.
        if quality.sample_rate.is_some_and(|rate| rate < 44_100) {
            return Level::VeryGood;
        }
        let more = quality.sample_rate.is_some_and(|rate| rate > 48_000) || quality.bit_depth.is_some_and(|bits| bits > 16);
        return if more { Level::Studio } else { Level::Lossless };
    }
    match richness(quality, seconds) {
        None => Level::Unknown,
        Some(bits) if bits < 110_000 => Level::Basic,
        Some(bits) if bits < 200_000 => Level::Good,
        Some(_) => Level::VeryGood,
    }
}

/// Whether the server keeps a copy this good.
pub fn allowed(level: Level, highest: Highest) -> bool {
    match highest {
        Highest::Compressed => level <= Level::VeryGood,
        Highest::Cd => level <= Level::Lossless,
        Highest::Any => true,
    }
}

/// Which of one source's own copies of a song to take: the best within the limit.
pub fn worth(quality: &Quality, seconds: i32, highest: Highest) -> (bool, Level) {
    let level = level(quality, seconds);
    (allowed(level, highest), level)
}

/// The best that the server keeps.
pub fn top(highest: Highest) -> Level {
    match highest {
        Highest::Compressed => Level::VeryGood,
        Highest::Cd => Level::Lossless,
        Highest::Any => Level::Studio,
    }
}

/// Whether a kept file's quality could be told: a known level, or a file found to be remade.
pub fn known(kept: &Quality, seconds: i32) -> bool {
    level(kept, seconds) != Level::Unknown || remade(kept)
}

/// Whether nothing within the limit could replace this.
pub fn at_best(kept: &Quality, seconds: i32, highest: Highest) -> bool {
    level(kept, seconds) >= top(highest)
}

/// Whether a kept file should make room for `new`. Only a step up that can be heard counts, so a
/// song is replaced a few times at most, and never back and forth.
pub fn replaces(kept: &Quality, new: &Quality, seconds: i32, highest: Highest) -> bool {
    let (old, better) = (level(kept, seconds), level(new, seconds));
    // A remade file may make room for a lossless one.
    if (old == Level::Unknown && !remade(kept)) || better <= old || !allowed(better, highest) {
        return false;
    }
    // Two files right at the edge of a step are the same to everybody.
    better >= Level::Lossless
        || richness(kept, seconds).zip(richness(new, seconds)).is_some_and(|(old, new)| new.saturating_mul(100) >= old.saturating_mul(115))
}

/// Whether a file turned out worse than its source said.
pub fn overstated(said: &Quality, found: &Quality, seconds: i32) -> bool {
    let (said, remade, found) = (level(said, seconds), remade(found), level(found, seconds));
    (found != Level::Unknown || remade) && found < said
}

/// Whether a file that arrived is better than the kept one, as both were looked at. A kept file whose quality can't be
/// told stays: it may be better than anything. A remade file only gives way to a lossless one: what it was made from
/// may have been better than a compressed copy.
pub fn improves(kept: &Quality, new: &Quality, seconds: i32, highest: Highest) -> bool {
    replaces(kept, new, seconds, highest)
}

/// What a copy that somebody picked has to be once it arrived, next to the kept file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Take {
    /// Better, as [`improves`] says: for a plugin used for every song it may improve.
    Better,
    /// At least as good: what a member may pick.
    AsGood,
    /// Anything within the limit, also smaller: what an administrator may pick.
    Any,
}

/// Whether a picked copy that arrived takes the kept file's place. Never one worse than its source said, nor one whose
/// quality can't be told, nor one above the server's limit.
pub fn takes(take: Take, kept: &Quality, new: &Quality, said: &Quality, seconds: i32, highest: Highest) -> bool {
    let found = level(new, seconds);
    if found == Level::Unknown || !allowed(found, highest) || overstated(said, new, seconds) {
        return false;
    }
    match take {
        Take::Better => improves(kept, new, seconds, highest),
        // Only a lossless copy is as good as a remade one, and nothing as one whose quality can't be told.
        Take::AsGood => {
            let old = if remade(kept) { Level::Lossless } else { level(kept, seconds) };
            old != Level::Unknown && found >= old
        }
        Take::Any => true,
    }
}

/// For somebody who asked for the best copy: the offers that may be better than what is kept, the most proven quality
/// first, whatever their speed. A claim that the source's figures prove comes before the same claim unproven.
pub fn best_proven(offers: &[Offer], kept: &Quality, seconds: i32, highest: Highest) -> Vec<usize> {
    // Only a lossless copy can be told better than a remade one, and nothing than a file of unknown quality.
    let old = if remade(kept) { Level::VeryGood } else { level(kept, seconds) };
    if old == Level::Unknown {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..offers.len()).filter(|&at| {
        let (level, _) = offers[at].proven();
        // What it says counts against the limit too, as that is what would come.
        level > old && allowed(level, highest) && allowed(offers[at].level(), highest) && offers[at].past.reliable()
    }).collect();
    order.sort_by_key(|&at| {
        let offer = &offers[at];
        let (level, proven) = offer.proven();
        (std::cmp::Reverse(level), !proven, offer.volunteer.is_some(), offer.start(), at)
    });
    order
}

/// Why a picked copy was taken: `why` says who picked it.
pub fn best_reason(offer: &Offer, why: &str) -> String {
    let (level, proven) = offer.proven();
    let name = offer.label();
    match proven {
        true => format!("{why}: {name} had a proven {} copy.", level.words()),
        false => format!("{why}: {name} had a {} copy.", level.words()),
    }
}

/// None without offers.
pub fn choose(offers: &[Offer], rules: &Rules) -> Option<Choice> {
    let fits = |offer: &Offer| allowed(offer.level(), rules.highest);
    let sound = |offer: &Offer| fits(offer) && offer.past.reliable();
    let quickest = offers.iter().filter(|offer| sound(offer)).map(Offer::start).min().unwrap_or_default();
    let quick = |offer: &Offer| offer.start() <= quickest.saturating_add(PATIENCE);
    let place = |offer: &Offer| rules.order.iter().position(|source| *source == offer.source).unwrap_or(rules.order.len());
    let mut order: Vec<usize> = (0..offers.len()).collect();
    // Smaller is better everywhere, and what comes first decides.
    order.sort_by_key(|&at| {
        let offer = &offers[at];
        let (worse, slower) = (Level::Studio as u8 - offer.level() as u8, (offer.start() - quickest.min(offer.start())) / STEP);
        let wish = match rules.mode {
            Mode::Balanced => [u32::from(!quick(offer)), worse.into()],
            Mode::Best => [worse.into(), 0],
            Mode::Fastest => [slower, worse.into()],
            Mode::Order => [place(offer) as u32, 0],
        };
        (!fits(offer), !offer.past.reliable(), wish, !offer.asked, slower, offer.volunteer.is_some(), place(offer), at)
    });
    let &first = order.first()?;
    let taken = &offers[first];
    let later = order.iter().copied().filter(|&at| rules.mode == Mode::Balanced && sound(&offers[at]) && offers[at].past.honest())
        .filter(|&at| replaces(&taken.quality, &offers[at].quality, taken.seconds, rules.highest))
        .max_by_key(|&at| (offers[at].level(), std::cmp::Reverse(order.iter().position(|other| *other == at))));
    let mut reason = reason(offers, taken, rules, &sound, &quick);
    if let Some(over) = offers.iter().find(|offer| !fits(offer)).filter(|_| fits(taken) && rules.mode != Mode::Order && offers.iter().filter(|offer| fits(offer)).count() > 1) {
        reason.push_str(&format!(" What {} offers is above this server’s quality limit.", over.label()));
    }
    if let Some(at) = later {
        reason.push_str(&format!(" A better copy from {} may replace it later.", offers[at].label()));
    }
    Some(Choice { order, later, reason })
}

fn reason(offers: &[Offer], taken: &Offer, rules: &Rules, sound: &dyn Fn(&Offer) -> bool, quick: &dyn Fn(&Offer) -> bool) -> String {
    let (name, level) = (taken.label(), taken.level());
    let others: Vec<&Offer> = offers.iter().filter(|offer| !std::ptr::eq(*offer, taken)).collect();
    if others.is_empty() {
        return format!("Only {name} had it.");
    }
    if !allowed(level, rules.highest) {
        return format!("No source had it within this server’s quality limit, so {name} was taken.");
    }
    if !taken.past.reliable() {
        return format!("Downloads often fail at every source that has it. {name} was taken.");
    }
    let rivals: Vec<&Offer> = others.into_iter().filter(|offer| sound(offer)).collect();
    if rivals.is_empty() {
        return format!("{name} was the only one that is reliable and within this server’s quality limit.");
    }
    let about = |offer: &Offer| match (offer.start() + 500) / 1000 {
        0 => "in less than a second".to_owned(),
        1 => "in about a second".to_owned(),
        seconds => format!("in about {seconds} seconds"),
    };
    // What decided between equals, if that is easily said.
    let equal = |group: &[&Offer]| {
        let same: Vec<_> = group.iter().filter(|offer| offer.level() == level).collect();
        let sooner = taken.past.start_ms.is_some() && same.iter().all(|offer| taken.start() + STEP <= offer.start());
        match (same.is_empty(), taken.asked, sooner) {
            (true, ..) => None,
            (_, true, _) => Some(", and it is the one that was picked"),
            (_, _, true) => Some(", and it usually starts sooner"),
            _ => Some(""),
        }
    };
    match rules.mode {
        Mode::Order => format!("{name} comes first in the order of sources."),
        Mode::Fastest if taken.past.start_ms.is_some() => format!("{name} usually starts soonest, {}.", about(taken)),
        Mode::Fastest => format!("{name} should start soonest."),
        Mode::Best if level == Level::Unknown => format!("No source says how good it is, so {name} was taken."),
        Mode::Best => match equal(&rivals) {
            Some(tie) => format!("No source had it in better quality than {name} ({}){tie}.", level.words()),
            None => format!("{name} had the best quality ({}).", level.words()),
        },
        Mode::Balanced => {
            let near: Vec<&Offer> = rivals.into_iter().filter(|offer| quick(offer)).collect();
            if near.is_empty() {
                format!("{name} starts much sooner than the others.")
            } else if level == Level::Unknown {
                format!("{name} starts quickly, and no quick source says how good it is.")
            } else if let Some(tie) = equal(&near) {
                format!("No quick source had it in better quality than {name} ({}){tie}.", level.words())
            } else {
                format!("{name} had the best quality ({}) of those that start quickly.", level.words())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lossy(codec: &str, bitrate: u32) -> Quality {
        Quality { codec: Some(codec.into()), lossless: Some(false), bitrate: Some(bitrate), ..Quality::default() }
    }

    fn lossless(sample_rate: u32, bit_depth: u32) -> Quality {
        Quality { codec: Some("flac".into()), lossless: Some(true), sample_rate: Some(sample_rate), bit_depth: Some(bit_depth), ..Quality::default() }
    }

    fn offer(name: &str, quality: Quality, start_ms: u32) -> Offer {
        Offer { source: name.to_lowercase(), name: name.into(), item: "1".into(), seconds: 200, quality, past: Past { start_ms: Some(start_ms), ..Past::default() }, ..Offer::default() }
    }

    fn with(mut offer: Offer, change: impl FnOnce(&mut Offer)) -> Offer {
        change(&mut offer);
        offer
    }

    #[test]
    fn codecs_are_compared_by_how_they_sound() {
        let cases = [
            (lossy("aac", 96), Level::Basic),
            (lossy("opus", 96), Level::Good),
            (lossy("mp3", 128), Level::Basic),
            (lossy("aac", 128), Level::Good),
            (lossy("opus", 160), Level::VeryGood),
            (lossy("mp3", 320), Level::VeryGood),
            (lossy("aac", 256), Level::VeryGood),
            (lossless(44_100, 16), Level::Lossless),
            (lossless(48_000, 16), Level::Lossless),
            (lossless(44_100, 24), Level::Studio),
            (lossless(96_000, 16), Level::Studio),
            (Quality { bytes: Some(3_200_000), ..Quality::default() }, Level::Good),
            (Quality::default(), Level::Unknown),
        ];
        for (quality, wanted) in cases {
            assert_eq!(level(&quality, 200), wanted, "{quality:?}");
        }
        assert_eq!(level(&Quality { bytes: Some(3_200_000), ..Quality::default() }, 0), Level::Unknown);
    }

    #[test]
    fn every_mode_takes_what_it_promises() {
        use Highest::*;
        use Mode::*;
        let opus = || offer("Tube", lossy("opus", 130), 900);
        let cd = || offer("Box", lossless(44_100, 16), 1_800);
        let slow = || offer("Shelf", lossless(44_100, 16), 9_000);
        let studio = || offer("Studio", lossless(96_000, 24), 1_500);
        let failing = |offer| with(offer, |offer| (offer.past.tried, offer.past.saved) = (10, 2));
        let lying = |offer| with(offer, |offer| (offer.past.tried, offer.past.saved, offer.past.overstated) = (10, 10, 4));
        let helped = |offer| with(offer, |offer| offer.volunteer = Some("w".into()));
        let picked = |offer| with(offer, |offer| offer.asked = true);
        let silent = |offer| with(offer, |offer| offer.quality = Quality::default());
        // Offers, mode, highest, order => order to try them in, what may follow, why.
        type Case = (Vec<Offer>, Mode, Highest, &'static [&'static str], &'static [usize], Option<usize>, &'static str);
        let cases: Vec<Case> = vec![
            (vec![opus()], Best, Cd, &[], &[0], None, "Only Tube had it."),
            (vec![helped(opus())], Balanced, Cd, &[], &[0], None, "Only Tube on a volunteer’s computer had it."),
            (vec![opus(), cd(), slow()], Balanced, Cd, &[], &[1, 0, 2], None, "Box had the best quality (lossless) of those that start quickly."),
            (vec![opus(), slow()], Balanced, Cd, &[], &[0, 1], Some(1), "Tube starts much sooner than the others. A better copy from Shelf may replace it later."),
            (vec![opus(), slow()], Balanced, Compressed, &[], &[0, 1], None, "Tube was the only one that is reliable and within this server’s quality limit."),
            (vec![opus(), slow()], Best, Cd, &[], &[1, 0], None, "Shelf had the best quality (lossless)."),
            (vec![slow(), cd()], Best, Cd, &[], &[1, 0], None, "No source had it in better quality than Box (lossless), and it usually starts sooner."),
            (vec![picked(slow()), cd()], Best, Cd, &[], &[0, 1], None, "No source had it in better quality than Shelf (lossless), and it is the one that was picked."),
            (vec![opus(), cd()], Fastest, Cd, &[], &[0, 1], None, "Tube usually starts soonest, in about a second."),
            (vec![cd(), with(opus(), |offer| offer.past.start_ms = None)], Fastest, Cd, &[], &[0, 1], None, "Box usually starts soonest, in about 2 seconds."),
            (vec![opus(), cd(), slow()], Order, Cd, &["shelf", "tube"], &[2, 0, 1], None, "Shelf comes first in the order of sources."),
            // The studio copy is too large for this server, unless nobody else has the song.
            (vec![studio(), cd()], Best, Cd, &[], &[1, 0], None, "Box was the only one that is reliable and within this server’s quality limit."),
            (vec![studio(), cd(), slow()], Best, Cd, &[], &[1, 2, 0], None, "No source had it in better quality than Box (lossless), and it usually starts sooner. What Studio offers is above this server’s quality limit."),
            (vec![studio(), cd()], Best, Any, &[], &[0, 1], None, "Studio had the best quality (studio quality)."),
            (vec![studio(), slow()], Best, Compressed, &[], &[0, 1], None, "No source had it within this server’s quality limit, so Studio was taken."),
            // Nobody trusts a source that often fails, or one that promises too much.
            (vec![failing(cd()), opus()], Best, Cd, &[], &[1, 0], None, "Tube was the only one that is reliable and within this server’s quality limit."),
            (vec![failing(cd()), failing(opus())], Best, Cd, &[], &[0, 1], None, "Downloads often fail at every source that has it. Box was taken."),
            (vec![lying(cd()), slow()], Best, Cd, &[], &[1, 0], None, "Shelf had the best quality (lossless)."),
            // The same from a volunteer: this server does it itself unless they are quicker.
            (vec![helped(cd()), cd()], Balanced, Cd, &[], &[1, 0], None, "No quick source had it in better quality than Box (lossless)."),
            (vec![cd(), with(helped(cd()), |offer| offer.past.start_ms = Some(400))], Balanced, Cd, &[], &[1, 0], None, "No quick source had it in better quality than Box on a volunteer’s computer (lossless), and it usually starts sooner."),
            (vec![silent(opus()), silent(cd())], Balanced, Cd, &[], &[0, 1], None, "Tube starts quickly, and no quick source says how good it is."),
            (vec![silent(opus()), silent(cd())], Best, Cd, &[], &[0, 1], None, "No source says how good it is, so Tube was taken."),
        ];
        for (at, (offers, mode, highest, order, wanted, later, why)) in cases.into_iter().enumerate() {
            let rules = Rules { mode, highest, order: order.iter().map(|source| source.to_string()).collect() };
            let choice = choose(&offers, &rules).unwrap();
            assert_eq!((&choice.order[..], choice.later, choice.reason.as_str()), (wanted, later, why), "case {at}");
        }
        assert_eq!(choose(&[], &Rules::default()), None);
        for mode in [Balanced, Best, Fastest, Order] {
            assert_eq!(Mode::named(mode.name()), Some(mode));
        }
        for highest in [Compressed, Cd, Any] {
            assert_eq!(Highest::named(highest.name()), Some(highest));
        }
    }

    #[test]
    fn a_kept_file_only_makes_room_for_a_clear_step_up() {
        let steps = [lossy("aac", 96), lossy("aac", 128), lossy("aac", 256), lossless(44_100, 16), lossless(96_000, 24)];
        for (old, kept) in steps.iter().enumerate() {
            for (new, offered) in steps.iter().enumerate() {
                assert_eq!(replaces(kept, offered, 200, Highest::Any), new > old, "{old} {new}");
            }
        }
        assert!(!replaces(&steps[3], &steps[4], 200, Highest::Cd));
        assert!(!replaces(&steps[2], &steps[3], 200, Highest::Compressed));
        assert!(!replaces(&lossy("aac", 195), &lossy("aac", 205), 200, Highest::Any), "next to each other");
        assert!(!replaces(&Quality::default(), &steps[3], 200, Highest::Any), "look at the kept file first");
        assert!(!replaces(&steps[0], &Quality::default(), 200, Highest::Any));
        // Nothing is looked for where nothing could replace it.
        for (highest, top) in [(Highest::Compressed, 2), (Highest::Cd, 3), (Highest::Any, 4)] {
            for (at, kept) in steps.iter().enumerate() {
                assert_eq!(at_best(kept, 200, highest), at >= top, "{at}");
                assert_eq!(at_best(kept, 200, highest), steps.iter().all(|offered| !replaces(kept, offered, 200, highest)), "{at}");
            }
        }
    }

    #[test]
    fn promises_are_compared_with_the_file() {
        assert!(overstated(&lossless(44_100, 16), &lossy("mp3", 320), 200));
        assert!(!overstated(&lossy("mp3", 320), &lossy("mp3", 300), 200));
        assert!(!overstated(&Quality::default(), &lossy("mp3", 64), 200));
        assert!(!overstated(&lossless(44_100, 16), &Quality::default(), 200));
        // An MP3 made into FLAC is no better than it was, however large.
        let remade = Quality { lossless: Some(false), bitrate: Some(1_400), ..lossless(96_000, 24) };
        assert!(overstated(&lossless(96_000, 24), &remade, 200) && !overstated(&Quality::default(), &remade, 200));
        assert!(!improves(&lossy("mp3", 128), &remade, 200, Highest::Any) && !replaces(&lossy("mp3", 128), &remade, 200, Highest::Any));
        assert!(replaces(&remade, &lossless(44_100, 16), 200, Highest::Cd) && !replaces(&remade, &lossy("aac", 256), 200, Highest::Cd));
        assert!(improves(&remade, &lossless(44_100, 16), 200, Highest::Cd) && !improves(&remade, &lossy("mp3", 128), 200, Highest::Cd));
        let offers = [offer("Lossy", lossy("aac", 256), 100), offer("Flac", lossless(44_100, 16), 100)];
        assert_eq!(best_proven(&offers, &remade, 200, Highest::Cd), [1]);
    }

    fn proved(offer: Offer, saved: u32, lossless: u32, overstated: u32) -> Offer {
        with(offer, |offer| offer.past = Past { tried: saved, saved, lossless, overstated, kbits: Some(if lossless * 2 > saved { 900 } else { 128 }), ..offer.past })
    }

    #[test]
    fn the_best_copy_goes_by_proven_quality_not_speed() {
        let kept = lossy("mp3", 128);
        let names = |offers: &[Offer], order: Vec<usize>| order.into_iter().map(|at| offers[at].name.clone()).collect::<Vec<_>>();
        // Proven lossless beats a quicker lossless claim without figures, and a quicker lesser copy.
        let offers = [offer("Quick", lossless(44_100, 16), 200), offer("Fast", lossy("aac", 256), 100), proved(offer("Proven", lossless(44_100, 16), 9_000), 10, 10, 0)];
        assert_eq!(names(&offers, best_proven(&offers, &kept, 200, Highest::Cd)), ["Proven", "Quick", "Fast"]);
        assert_eq!(best_reason(&offers[2], "Picked in Versions"), "Picked in Versions: Proven had a proven lossless copy.");
        assert_eq!(best_reason(&offers[0], "Picked in Versions"), "Picked in Versions: Quick had a lossless copy.");
        // One that overstated keeps only what its files showed.
        let offers = [proved(offer("Liar", lossless(44_100, 16), 100), 10, 0, 6), proved(offer("Honest", lossy("aac", 256), 900), 10, 0, 0)];
        assert_eq!(offers[0].proven(), (Level::Good, true));
        assert_eq!(names(&offers, best_proven(&offers, &kept, 200, Highest::Cd)), ["Honest", "Liar"]);
        // One that doesn't say counts at what it has shown.
        let quiet = proved(offer("Quiet", Quality::default(), 100), 10, 9, 0);
        assert_eq!(quiet.proven(), (Level::Lossless, true));
        assert!(best_proven(&[offer("Silent", Quality::default(), 100)], &kept, 200, Highest::Cd).is_empty());
        // The server's limit still counts, and nothing that isn't better.
        let offers = [offer("Studio", lossless(96_000, 24), 100), offer("Same", lossy("mp3", 128), 100), offer("Cd", lossless(44_100, 16), 4_000)];
        assert_eq!(names(&offers, best_proven(&offers, &kept, 200, Highest::Cd)), ["Cd"]);
        assert!(best_proven(&offers, &kept, 200, Highest::Compressed).is_empty());
        assert!(best_proven(&offers, &lossless(44_100, 16), 200, Highest::Cd).is_empty());
        // A kept file whose quality can't be told, such as one ffprobe couldn't read, is never replaced.
        assert!(best_proven(&offers, &Quality::default(), 200, Highest::Cd).is_empty());
        assert!(!improves(&Quality::default(), &lossy("mp3", 128), 200, Highest::Cd) && !improves(&Quality::default(), &lossless(44_100, 16), 200, Highest::Cd));
        assert!(!improves(&kept, &lossy("mp3", 128), 200, Highest::Cd));
    }

    #[test]
    fn only_what_files_proved_counts_and_a_fake_loses_its_standing() {
        // More than a CD holds is never taken on a claim alone: a CD made into 24/96 looks the same.
        let cds = lossless(44_100, 16);
        let upsampled = [offer("New", lossless(96_000, 24), 100), proved(offer("Known", lossless(96_000, 24), 100), 10, 10, 0)];
        for one in &upsampled {
            assert_eq!(one.proven(), (Level::Lossless, false), "{}", one.name);
        }
        assert!(best_proven(&upsampled, &cds, 200, Highest::Any).is_empty());
        let proven_cd = proved(offer("Proven", lossless(44_100, 16), 9_000), 10, 10, 0);
        let offers = [upsampled[0].clone(), proven_cd];
        let names: Vec<_> = best_proven(&offers, &lossy("mp3", 128), 200, Highest::Any).into_iter().map(|at| offers[at].name.clone()).collect();
        assert_eq!(names, ["Proven", "New"]);
        // A quiet source is taken for what its files showed, and a fake counts against that.
        let quiet = proved(offer("Quiet", Quality::default(), 100), 10, 10, 0);
        let remade = Quality { lossless: Some(false), bitrate: Some(1_400), ..lossless(44_100, 16) };
        assert!(overstated(&quiet.said(), &remade, 200) && !overstated(&quiet.said(), &lossless(44_100, 16), 200));
        assert_eq!(offer("Silent", Quality::default(), 100).said(), Quality::default());
        // Caught often, it is very good at most, whatever its real files showed.
        let caught = with(quiet, |offer| offer.past.overstated = 3);
        assert_eq!(caught.proven().0, Level::VeryGood);
        assert!(best_proven(&[caught], &lossy("aac", 256), 200, Highest::Cd).is_empty());
        // Lossless below CD's sample rate is no better than a very good compressed copy.
        assert_eq!(level(&lossless(32_000, 16), 200), Level::VeryGood);
        assert!(!improves(&lossy("aac", 256), &lossless(32_000, 16), 200, Highest::Cd));
    }

    #[test]
    fn a_picked_copy_is_taken_only_for_what_it_is() {
        let (mp3, aac, cd) = (lossy("mp3", 128), lossy("aac", 256), lossless(44_100, 16));
        let remade = Quality { lossless: Some(false), bitrate: Some(1_400), ..lossless(44_100, 16) };
        // A member's pick is at least as good; an administrator's may be smaller; a run's is better.
        assert!(takes(Take::AsGood, &aac, &aac, &aac, 200, Highest::Cd) && !takes(Take::AsGood, &aac, &mp3, &mp3, 200, Highest::Cd));
        assert!(takes(Take::Any, &cd, &mp3, &mp3, 200, Highest::Cd) && !takes(Take::Better, &aac, &aac, &aac, 200, Highest::Cd));
        assert!(takes(Take::Better, &mp3, &cd, &cd, 200, Highest::Cd));
        // Never a fake, nor above the limit, nor something whose quality can't be told.
        for take in [Take::Better, Take::AsGood, Take::Any] {
            assert!(!takes(take, &mp3, &remade, &cd, 200, Highest::Any), "{take:?}");
            assert!(!takes(take, &mp3, &aac, &cd, 200, Highest::Any), "{take:?}: said lossless, came compressed");
            assert!(!takes(take, &mp3, &cd, &cd, 200, Highest::Compressed), "{take:?}");
            assert!(!takes(take, &mp3, &Quality::default(), &Quality::default(), 200, Highest::Any), "{take:?}");
        }
        assert!(takes(Take::AsGood, &remade, &cd, &cd, 200, Highest::Cd) && !takes(Take::AsGood, &remade, &aac, &aac, 200, Highest::Cd));
        assert!(!takes(Take::AsGood, &Quality::default(), &cd, &cd, 200, Highest::Cd) && takes(Take::Any, &Quality::default(), &cd, &cd, 200, Highest::Cd));
        // Caught saying more than its files were, it is distrusted while it says that.
        let fake = with(offer("Fake", cd.clone(), 100), |offer| offer.past = Past { tried: 1, saved: 1, overstated: 1, ..offer.past });
        assert!(fake.caught() && !offer("New", cd.clone(), 100).caught());
        assert!(!with(fake, |offer| offer.quality = Quality::default()).caught());
        assert!(!proved(offer("Honest", cd, 100), 10, 10, 0).caught() && !proved(offer("Once", lossless(96_000, 24), 100), 200, 190, 1).caught());
    }

    #[test]
    fn a_sources_ceiling_is_the_most_its_offers_can_count_for() {
        let past = |saved: u32, lossless: u32, overstated: u32| proved(offer("Any", Quality::default(), 100), saved, lossless, overstated).past;
        // Honest or new: whatever it says, up to the limit.
        assert_eq!(Past::default().ceiling(Highest::Cd), Level::Lossless);
        assert_eq!(past(10, 0, 0).ceiling(Highest::Any), Level::Lossless);
        // Said too much often: very good at most.
        assert_eq!(past(10, 10, 3).ceiling(Highest::Cd), Level::VeryGood);
        assert_eq!(past(10, 10, 0).ceiling(Highest::Compressed), Level::VeryGood);
        // Said too much before: only what its files showed.
        assert_eq!(past(10, 0, 6).ceiling(Highest::Cd), Level::Good);
        assert_eq!(past(10, 9, 1).ceiling(Highest::Any), Level::Lossless);
        assert_eq!(past(2, 0, 1).ceiling(Highest::Cd), Level::Unknown);
        // Downloads that mostly fail count for nothing.
        assert_eq!(Past { tried: 10, saved: 2, ..Past::default() }.ceiling(Highest::Cd), Level::Unknown);
        // No offer of the source is ever taken above it.
        let kept = lossy("mp3", 96);
        for (saved, flac, overstated) in [(0, 0, 0), (10, 0, 6), (10, 9, 1), (2, 0, 1), (10, 10, 0)] {
            for quality in [lossless(96_000, 24), lossless(44_100, 16), lossy("aac", 256), lossy("mp3", 128), Quality::default()] {
                for highest in [Highest::Compressed, Highest::Cd, Highest::Any] {
                    let one = [proved(offer("One", quality.clone(), 100), saved, flac, overstated)];
                    if let Some(&at) = best_proven(&one, &kept, 200, highest).first() {
                        assert!(one[at].proven().0 <= one[at].past.ceiling(highest), "{saved} {flac} {overstated} {quality:?} {highest:?}");
                    }
                }
            }
        }
        assert_eq!(top(Highest::Cd), Level::Lossless);
    }
}
