use std::io::{self, Read, Seek, SeekFrom};

use lofty::{
    config::{apply_global_options, GlobalOptions, ParseOptions, ParsingMode},
    file::{AudioFile, FileType, TaggedFileExt},
    iff::{
        aiff::{AiffCompressionType, AiffFile},
        wav::{WavFile, WavFormat},
    },
    mp4::{Mp4Codec, Mp4File},
    mpeg::{Layer, MpegFile},
    picture::PictureType,
    probe::Probe,
    tag::{Accessor, ItemKey},
};

use crate::proto::AudioMetadata;

const MAX_READ: u64 = 8 * 1024 * 1024;
const MAX_TEXT: usize = 256;
const MAX_IMAGE: usize = 1024 * 1024;

pub struct ParsedMetadata {
    pub metadata: AudioMetadata,
    pub duration_ms: Option<u64>,
    pub codec: Option<String>,
}

struct Budget<R> {
    reader: R,
    remaining: u64,
    io_error: Option<io::ErrorKind>,
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            self.io_error = Some(io::ErrorKind::Other);
            return Err(io::Error::other("metadata read budget exceeded"));
        }
        let len = buf.len().min(self.remaining as usize);
        match self.reader.read(&mut buf[..len]) {
            Ok(n) => {
                self.remaining -= n as u64;
                Ok(n)
            }
            Err(e) => {
                self.io_error = Some(e.kind());
                Err(e)
            }
        }
    }
}

impl<R: Seek> Seek for Budget<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.reader
            .seek(position)
            .inspect_err(|e| self.io_error = Some(e.kind()))
    }
}

pub fn artwork<R: Read + Seek>(reader: &mut R) -> io::Result<Option<(Vec<u8>, String)>> {
    apply_global_options(
        GlobalOptions::new()
            .allocation_limit(2 * 1024 * 1024)
            .preserve_format_specific_items(false),
    );
    let mut reader = Budget {
        reader,
        remaining: MAX_READ,
        io_error: None,
    };
    reader.seek(SeekFrom::Start(0))?;
    let result = Probe::new(&mut reader)
        .options(
            ParseOptions::new()
                .read_properties(false)
                .parsing_mode(ParsingMode::Strict),
        )
        .guess_file_type()
        .and_then(|probe| probe.read().map_err(io::Error::other));
    if let Some(kind) = reader.io_error {
        return Err(io::Error::new(kind, "media artwork read failed"));
    }
    let file = result?;
    let pictures: Vec<_> = file.tags().iter().flat_map(|tag| tag.pictures()).collect();
    let picture = pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first());
    let Some(picture) = picture else {
        return Ok(None);
    };
    let data = picture.data();
    let content_type = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "image/gif"
    } else if data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return Err(io::Error::other("unsupported embedded image"));
    };
    if data.len() > MAX_IMAGE {
        return Err(io::Error::other("embedded image exceeds budget"));
    }
    Ok(Some((data.to_vec(), content_type.to_owned())))
}

fn bounded_text(value: &str) -> String {
    let mut result = String::new();
    for c in value
        .split('\0')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
    {
        if result.len() + c.len_utf8() > MAX_TEXT {
            break;
        }
        result.push(c);
    }
    result.trim().to_owned()
}

fn codec<R: Read + Seek>(reader: &mut R, file_type: FileType) -> Option<&'static str> {
    let options = ParseOptions::new().read_tags(false).read_cover_art(false);
    match file_type {
        FileType::Aac => Some("aac"),
        FileType::Flac => Some("flac"),
        FileType::Opus => Some("opus"),
        FileType::Vorbis => Some("vorbis"),
        FileType::Speex => Some("speex"),
        FileType::Mpeg => {
            let file = MpegFile::read_from(reader, options).ok()?;
            Some(match file.properties().layer() {
                Layer::Layer1 => "mp1",
                Layer::Layer2 => "mp2",
                Layer::Layer3 => "mp3",
            })
        }
        FileType::Mp4 => {
            let file = Mp4File::read_from(reader, options).ok()?;
            match file.properties().codec() {
                Mp4Codec::AAC => Some("aac"),
                Mp4Codec::ALAC => Some("alac"),
                Mp4Codec::MP3 => Some("mp3"),
                Mp4Codec::FLAC => Some("flac"),
                _ => None,
            }
        }
        FileType::Wav => {
            let file = WavFile::read_from(reader, options).ok()?;
            match file.properties().format() {
                WavFormat::PCM => Some("pcm"),
                WavFormat::IEEE_FLOAT => Some("pcm_float"),
                WavFormat::Other(_) => None,
            }
        }
        FileType::Aiff => {
            let file = AiffFile::read_from(reader, options).ok()?;
            match file.properties().compression_type() {
                None | Some(AiffCompressionType::None | AiffCompressionType::sowt) => Some("pcm"),
                Some(
                    AiffCompressionType::fl32
                    | AiffCompressionType::fl64
                    | AiffCompressionType::FL32,
                ) => Some("pcm_float"),
                Some(AiffCompressionType::alaw | AiffCompressionType::ALAW) => Some("alaw"),
                Some(AiffCompressionType::ulaw | AiffCompressionType::ULAW) => Some("mulaw"),
                _ => None,
            }
        }
        _ => None,
    }
}

fn adts_duration_ms<R: Read + Seek>(reader: &mut R) -> io::Result<Option<u64>> {
    const SAMPLE_RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    const MAX_FRAMES: usize = 65_536;
    let end = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut first = [0; 10];
    if end < first.len() as u64 {
        return Ok(None);
    }
    reader.read_exact(&mut first)?;
    let mut pos = if &first[..3] == b"ID3" {
        if first[6..10].iter().any(|b| b & 0x80 != 0) {
            return Ok(None);
        }
        10 + u64::from(first[3] == 4 && first[5] & 0x10 != 0) * 10
            + first[6..10]
                .iter()
                .fold(0u64, |size, b| (size << 7) | u64::from(*b))
    } else {
        0
    };
    let mut samples = 0u64;
    let mut rate = None;
    for _ in 0..MAX_FRAMES {
        if pos == end {
            return Ok(rate.map(|rate| samples * 1000 / u64::from(rate)));
        }
        if pos > end || end - pos < 7 {
            return Ok(None);
        }
        reader.seek(SeekFrom::Start(pos))?;
        let mut header = [0; 7];
        reader.read_exact(&mut header)?;
        if end - pos == 128 && &header[..3] == b"TAG" {
            return Ok(rate.map(|rate| samples * 1000 / u64::from(rate)));
        }
        if header[0] != 0xff || header[1] & 0xf6 != 0xf0 {
            return Ok(None);
        }
        let Some(&sample_rate) = SAMPLE_RATES.get(usize::from((header[2] >> 2) & 0x0f)) else {
            return Ok(None);
        };
        if rate.is_some_and(|prior| prior != sample_rate) {
            return Ok(None);
        }
        rate = Some(sample_rate);
        let frame_size = (u64::from(header[3] & 3) << 11)
            | (u64::from(header[4]) << 3)
            | u64::from(header[5] >> 5);
        let minimum = if header[1] & 1 == 0 { 9 } else { 7 };
        if frame_size < minimum || frame_size > end - pos {
            return Ok(None);
        }
        samples += 1024 * (u64::from(header[6] & 3) + 1);
        pos += frame_size;
    }
    if pos == end {
        return Ok(rate.map(|rate| samples * 1000 / u64::from(rate)));
    }
    Ok(None)
}

pub fn parse<R: Read + Seek>(reader: &mut R, fallback: &str) -> io::Result<ParsedMetadata> {
    apply_global_options(
        GlobalOptions::new()
            .allocation_limit(2 * 1024 * 1024)
            .preserve_format_specific_items(false),
    );
    let mut result = ParsedMetadata {
        metadata: AudioMetadata::default(),
        duration_ms: None,
        codec: None,
    };
    let mut reader = Budget {
        reader,
        remaining: MAX_READ,
        io_error: None,
    };
    reader.seek(SeekFrom::Start(0))?;
    let options = ParseOptions::new().read_cover_art(false);
    let parsed = Probe::new(&mut reader)
        .options(options)
        .guess_file_type()
        .and_then(|probe| probe.read().map_err(io::Error::other));
    if let Ok(file) = parsed {
        let metadata = &mut result.metadata;
        let primary = file.primary_tag();
        for tag in primary.into_iter().chain(file.tags().iter()) {
            for (dst, value) in [
                (&mut metadata.title, tag.title().map(|s| s.into_owned())),
                (&mut metadata.artist, tag.artist().map(|s| s.into_owned())),
                (&mut metadata.album, tag.album().map(|s| s.into_owned())),
                (
                    &mut metadata.track,
                    tag.get_string(ItemKey::TrackNumber)
                        .map(str::to_owned)
                        .or_else(|| tag.track().map(|n| n.to_string())),
                ),
                (
                    &mut metadata.disc,
                    tag.get_string(ItemKey::DiscNumber)
                        .map(str::to_owned)
                        .or_else(|| tag.disk().map(|n| n.to_string())),
                ),
                (
                    &mut metadata.year,
                    tag.get_string(ItemKey::RecordingDate)
                        .or_else(|| tag.get_string(ItemKey::Year))
                        .map(str::to_owned),
                ),
            ] {
                if dst.is_empty() {
                    if let Some(value) = value {
                        *dst = bounded_text(&value);
                    }
                }
            }
        }
        let duration = file.properties().duration().as_millis();
        result.duration_ms = u64::try_from(duration).ok().filter(|n| *n > 0);
        let file_type = file.file_type();
        if file_type == FileType::Aac && result.duration_ms.is_none() {
            result.duration_ms = adts_duration_ms(&mut reader)
                .unwrap_or(None)
                .filter(|n| *n > 0);
        }
        reader.seek(SeekFrom::Start(0))?;
        result.codec = codec(&mut reader, file_type).map(str::to_owned);
    }
    if let Some(kind) = reader.io_error {
        return Err(io::Error::new(kind, "media metadata read failed"));
    }
    if result.metadata.title.is_empty() {
        result.metadata.title = bounded_text(fallback);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, io::Cursor, path::Path};

    fn with_picture(image: &[u8]) -> Vec<u8> {
        let original = include_bytes!("../tests/fixtures/fixture.mp3");
        let skip = if original.starts_with(b"ID3") {
            10 + original[6..10]
                .iter()
                .fold(0usize, |n, b| (n << 7) | usize::from(*b))
        } else {
            0
        };
        let mut frame = b"\0image/png\0\x03\0".to_vec();
        frame.extend_from_slice(image);
        let mut tag = b"APIC".to_vec();
        tag.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        tag.extend_from_slice(&[0, 0]);
        tag.extend_from_slice(&frame);
        let len = tag.len();
        let mut bytes = b"ID3\x03\0\0".to_vec();
        bytes.extend_from_slice(&[
            ((len >> 21) & 127) as u8,
            ((len >> 14) & 127) as u8,
            ((len >> 7) & 127) as u8,
            (len & 127) as u8,
        ]);
        bytes.extend_from_slice(&tag);
        bytes.extend_from_slice(&original[skip..]);
        bytes
    }

    #[test]
    fn reads_embedded_art_and_rejects_bad_or_large_images() {
        let png = b"\x89PNG\r\n\x1a\nfixture";
        assert_eq!(
            artwork(&mut Cursor::new(with_picture(png))).unwrap(),
            Some((png.to_vec(), "image/png".to_owned()))
        );
        assert!(artwork(
            &mut File::open(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fixture.mp3")
            )
            .unwrap()
        )
        .unwrap()
        .is_none());
        assert!(artwork(&mut Cursor::new(with_picture(b"<svg/>"))).is_err());
        let mut large = vec![0; MAX_IMAGE + 1];
        large[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        assert!(artwork(&mut Cursor::new(with_picture(&large))).is_err());
        assert!(artwork(&mut Cursor::new(b"not audio")).is_err());
    }

    #[test]
    fn reads_tags_duration_and_content_codec_for_supported_formats() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for (extension, expected_codec) in [
            ("mp3", "mp3"),
            ("flac", "flac"),
            ("ogg", "vorbis"),
            ("opus", "opus"),
            ("m4a", "aac"),
            ("aac", "aac"),
            ("wav", "pcm"),
            ("aiff", "pcm"),
        ] {
            let mut file = File::open(fixtures.join(format!("fixture.{extension}"))).unwrap();
            let parsed = parse(&mut file, "fallback").unwrap();
            assert_eq!(parsed.metadata.title, "Fixture Title", "{extension}");
            if extension != "aiff" {
                assert_eq!(parsed.metadata.artist, "Fixture Artist", "{extension}");
            }
            if extension != "aiff" {
                assert_eq!(parsed.metadata.album, "Fixture Album", "{extension}");
                assert_eq!(parsed.metadata.track, "3", "{extension}");
                assert_eq!(parsed.metadata.year, "2020", "{extension}");
            }
            if extension != "aiff" && extension != "wav" {
                assert_eq!(parsed.metadata.disc, "2", "{extension}");
            }
            assert_eq!(parsed.codec.as_deref(), Some(expected_codec), "{extension}");
            assert!(
                parsed.duration_ms.is_some_and(|n| (400..=800).contains(&n)),
                "{extension}: {:?}",
                parsed.duration_ms
            );
        }
        let mut file = File::open(fixtures.join("fixture-alac.m4a")).unwrap();
        let parsed = parse(&mut file, "fallback").unwrap();
        assert_eq!(parsed.codec.as_deref(), Some("alac"));
        assert_eq!(parsed.metadata.title, "Fixture Title");
    }

    #[test]
    fn malformed_input_has_bounded_fallback_and_unknown_properties() {
        let mut malformed = Cursor::new(b"ID3\x04\0\0\x7f\x7f\x7f\x7f".to_vec());
        let result = parse(&mut malformed, "fallback").unwrap();
        assert_eq!(result.metadata.title, "fallback");
        assert!(result.codec.is_none() && result.duration_ms.is_none());
        assert_eq!(bounded_text(&"é".repeat(200)).len(), MAX_TEXT);
    }

    #[test]
    fn adts_duration_is_bounded_and_rejects_truncated_frames() {
        let frame = [0xff, 0xf1, 0x6c, 0x80, 0x00, 0xff, 0xfc];
        let mut two_frames = Cursor::new(frame.repeat(2));
        assert_eq!(adts_duration_ms(&mut two_frames).unwrap(), Some(256));
        let mut too_many = Cursor::new(frame.repeat(65_537));
        assert_eq!(adts_duration_ms(&mut too_many).unwrap(), None);
        let mut truncated = Cursor::new([frame.as_slice(), &[0xff, 0xf1]].concat());
        assert_eq!(adts_duration_ms(&mut truncated).unwrap(), None);
        let tag_header = b"ID3\x04\0\x10\0\0\0\0";
        let mut footer = Cursor::new([tag_header.as_slice(), &[0; 10], frame.as_slice()].concat());
        assert_eq!(adts_duration_ms(&mut footer).unwrap(), Some(128));
    }

    #[test]
    fn filesystem_read_errors_are_not_reported_as_empty_tags() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            }
        }
        impl Seek for Broken {
            fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
                Ok(0)
            }
        }
        assert_eq!(
            parse(&mut Broken, "fallback").err().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
