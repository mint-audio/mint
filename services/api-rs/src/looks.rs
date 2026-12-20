//! Pictures the way a theme shows them, for apps that can't redraw one themselves (the browser does its own,
//! `apps/web/src/lib/covers.ts`), and the game's pictures ready to use on a phone.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use std::io::{Cursor, Read};

/// The same cover drawn at once by a page full of them stays within a few cores.
static DRAWING: Semaphore = Semaphore::const_new(4);
const LARGEST: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Look {
    Pixel,
    /// Pixels, or smooth, in four colours from dark to light.
    Dither([[f32; 3]; 4]),
    Tone([[f32; 3]; 4]),
}

fn color(text: &str) -> Option<[f32; 3]> {
    if text.len() != 6 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&text[at..at + 2], 16).ok().map(f32::from);
    Some([part(0)?, part(2)?, part(4)?])
}

/// `look=pixel`, or `look=dither` and `look=tone` with `inks=` four colours joined by `-`. `Ok(None)` when no look is asked for.
fn wanted(query: &str) -> Result<Option<Look>, ()> {
    let get = |name: &str| url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    let Some(look) = get("look") else { return Ok(None) };
    let inks = || {
        let colors: Vec<_> = get("inks").unwrap_or_default().split('-').map(color).collect::<Option<_>>()?;
        <[[f32; 3]; 4]>::try_from(colors).ok()
    };
    match look.as_str() {
        "pixel" => Some(Look::Pixel),
        "dither" => inks().map(Look::Dither),
        "tone" => inks().map(Look::Tone),
        _ => None,
    }
    .map(Some)
    .ok_or(())
}

fn read(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(6_000);
    limits.max_image_height = Some(6_000);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

/// A still of a video without the black bars around it, and where it is a cover between two plain sides, only the
/// cover. None: there is nothing to cut off.
pub(super) fn unframed(bytes: &[u8]) -> Option<Vec<u8>> {
    let picture = read(bytes)?.to_rgb8();
    let (width, height) = picture.dimensions();
    let dark = |x: u32, y: u32| picture.get_pixel(x, y).0.iter().all(|part| *part < 24);
    let row = |y: u32| (0..width).all(|x| dark(x, y));
    let top = (0..height / 2).take_while(|y| row(*y)).count() as u32;
    let bottom = (0..height / 2).take_while(|y| row(height - 1 - y)).count() as u32;
    // Nothing but black.
    if top + bottom >= height * 4 / 5 { return None; }
    // Bars are equally high. A dark picture isn't a bar, nor is the edge of a night sky.
    let bars = |one: u32, other: u32, of: u32| one.min(other) * 30 > of && one.abs_diff(other) * 25 <= of;
    let (mut y, mut high) = (0, height);
    // One line more, where the bar and the picture run into each other.
    if bars(top, bottom, height) { (y, high) = (top + 1, height - top - bottom - 2); }
    let column = |x: u32| (y..y + high).all(|y| dark(x, y));
    let left = (0..width / 2).take_while(|x| column(*x)).count() as u32;
    let right = (0..width / 2).take_while(|x| column(width - 1 - x)).count() as u32;
    if left + right >= width * 4 / 5 { return None; }
    let (mut x, mut wide) = (0, width);
    if bars(left, right, width) { (x, wide) = (left + 1, width - left - right - 2); }
    if wide > high + high / 5 {
        let side = (wide - high) / 2;
        // Nearly every pixel of a plain side has the same colour. Next to the cover they run into each other.
        let plain = |from: u32, to: u32| {
            let middle = picture.get_pixel((from + to) / 2, y + high / 2).0;
            let (mut all, mut same) = (0u32, 0u32);
            for (x, y) in (from..to).step_by(3).flat_map(|x| (y..y + high).step_by(3).map(move |y| (x, y))) {
                all += 1;
                same += u32::from(picture.get_pixel(x, y).0.iter().zip(middle).all(|(one, other)| one.abs_diff(other) <= 10));
            }
            all > 0 && same * 100 >= all * 97
        };
        let edge = (side / 12).max(2);
        if side > 2 * edge && plain(x, x + side - edge) && plain(x + wide - side + edge, x + wide) { (x, wide) = (x + side, high); }
    }
    if (wide, high) == (width, height) { return None; }
    let mut out = Vec::new();
    image::imageops::crop_imm(&picture, x, y, wide, high).to_image().write_with_encoder(JpegEncoder::new_with_quality(&mut out, 92)).ok()?;
    Some(out)
}

/// How many times as long as its short side a picture is.
fn long(picture: &DynamicImage) -> f64 {
    let (width, height) = (picture.width(), picture.height());
    f64::from(width.max(height)) / f64::from(width.min(height).max(1))
}

/// What of a picture is shown, and how large that gets with `size` pixels along its short side: a square, or
/// for a picture that is clearly wider or higher its own shape, up to three times as long.
fn framed(picture: &DynamicImage, size: u32) -> ([u32; 2], [u32; 2]) {
    let (width, height) = (picture.width(), picture.height());
    let side = width.min(height);
    let ratio = long(picture);
    let long = |size: u32| if ratio > 1.2 { (f64::from(size) * ratio.min(3.)).round() as u32 } else { size };
    if width >= height { ([long(side).min(width), side], [long(size), size]) } else { ([side, long(side).min(height)], [size, long(size)]) }
}

fn redraw(bytes: &[u8], look: Look) -> Option<(Vec<u8>, &'static str)> {
    const BAYER: [f32; 16] = [0., 8., 2., 10., 12., 4., 14., 6., 3., 11., 1., 9., 15., 7., 13., 5.];
    let (size, shown) = match look {
        Look::Pixel => (32, 12),
        Look::Dither(_) => (64, 6),
        Look::Tone(_) => (384, 1),
    };
    let picture = read(bytes)?;
    // A scene is shown large and would be nothing but squares with as few pixels as a cover.
    let (size, shown) = if long(&picture) > 1.2 { (size * 2, (shown / 2).max(1)) } else { (size, shown) };
    let ([width, height], [across, down]) = framed(&picture, size);
    let mut small = picture.crop_imm((picture.width() - width) / 2, (picture.height() - height) / 2, width, height).resize_exact(across, down, FilterType::Triangle).to_rgb8();
    let gray = |pixel: &image::Rgb<u8>| f32::from(pixel[0]) * 0.3 + f32::from(pixel[1]) * 0.59 + f32::from(pixel[2]) * 0.11;
    match look {
        // Fewer shades and a little more colour, as if someone had painted it by hand.
        Look::Pixel => small.pixels_mut().for_each(|pixel| {
            let middle = gray(pixel);
            pixel.0 = pixel.0.map(|part| (((middle + (f32::from(part) - middle) * 1.3) / 20.).round() * 20.) as u8);
        }),
        Look::Dither(inks) | Look::Tone(inks) => {
            // From its own darkest to its lightest, or a dim cover becomes a black square.
            let mut sorted: Vec<f32> = small.pixels().map(gray).collect();
            sorted.sort_by(f32::total_cmp);
            let (low, high) = (sorted[sorted.len() * 3 / 100], sorted[sorted.len() * 97 / 100]);
            for (x, y, pixel) in small.enumerate_pixels_mut() {
                let level = ((gray(pixel) - low) / (high - low).max(24.)).clamp(0., 1.) * 3.;
                let base = level.floor().min(2.);
                let mut share = level - base;
                if matches!(look, Look::Dither(_)) {
                    share = if share > (BAYER[((y % 4) * 4 + x % 4) as usize] + 0.5) / 16. { 1. } else { 0. };
                }
                let (from, to) = (inks[base as usize], inks[base as usize + 1]);
                pixel.0 = std::array::from_fn(|at| (from[at] + (to[at] - from[at]) * share) as u8);
            }
        }
    }
    let mut out = Vec::new();
    if matches!(look, Look::Tone(_)) {
        small.write_with_encoder(JpegEncoder::new_with_quality(&mut out, 88)).ok()?;
        return Some((out, "image/jpeg"));
    }
    // Phones smooth what they enlarge, so each pixel is sent as a square.
    image::imageops::resize(&small, across * shown, down * shown, FilterType::Nearest).write_to(&mut Cursor::new(&mut out), ImageFormat::Png).ok()?;
    Some((out, "image/png"))
}

/// The colour people would name for a picture: the one that covers most of it, where strong ones count for more than
/// gray, black and white.
pub(super) fn strongest(bytes: &[u8]) -> Option<[u8; 3]> {
    let small = read(bytes)?.resize_exact(32, 32, FilterType::Triangle).to_rgb8();
    let mut bins = vec![(0f32, [0f32; 3]); 512];
    for image::Rgb(pixel) in small.pixels() {
        let (high, low) = (pixel.iter().max()?, pixel.iter().min()?);
        let strength = f32::from(high - low) / 255. * (1. - (f32::from(*high) / 255. - 0.7).abs());
        let (sum, parts) = &mut bins[pixel.iter().fold(0, |bin, part| bin * 8 + usize::from(part / 32))];
        let weight = 0.03 + strength;
        *sum += weight;
        for (part, value) in parts.iter_mut().zip(pixel) { *part += f32::from(*value) * weight; }
    }
    let (sum, parts) = bins.into_iter().max_by(|(a, _), (b, _)| a.total_cmp(b))?;
    Some(parts.map(|part| (part / sum).round() as u8))
}

/// Around the routes that answer with a cover: the same picture, redrawn when the address asks for it.
pub(super) async fn covers(mut request: Request, next: axum::middleware::Next) -> Response {
    let look = match wanted(request.uri().query().unwrap_or_default()) {
        Ok(Some(look)) => look,
        Ok(None) => return next.run(request).await,
        Err(()) => return artwork_error(StatusCode::BAD_REQUEST),
    };
    // Its tag names the picture before it is redrawn.
    let known = request.headers_mut().remove(header::IF_NONE_MATCH);
    let head = request.method() == Method::HEAD;
    let response = next.run(request).await;
    if response.status() != StatusCode::OK || head {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let tag = parts.headers.get(header::ETAG).and_then(|tag| tag.to_str().ok()).map(|tag| format!("\"look-{}\"", tag.trim_matches('"')));
    parts.headers.remove(header::ETAG);
    if let Some(value) = tag.as_deref().and_then(|tag| HeaderValue::from_str(tag).ok()) {
        if known.as_ref() == Some(&value) {
            parts.status = StatusCode::NOT_MODIFIED;
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.insert(header::ETAG, value);
            return Response::from_parts(parts, Body::empty());
        }
        parts.headers.insert(header::ETAG, value);
    }
    let Ok(bytes) = axum::body::to_bytes(body, LARGEST).await else {
        return artwork_error(StatusCode::BAD_GATEWAY);
    };
    let Ok(_permit) = DRAWING.acquire().await else {
        return artwork_error(StatusCode::SERVICE_UNAVAILABLE);
    };
    let plain = bytes.clone();
    // A picture Mint can't read is shown as it is.
    let body = match tokio::task::spawn_blocking(move || redraw(&plain, look)).await {
        Ok(Some((drawn, kind))) => {
            parts.headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
            drawn.into()
        }
        _ => bytes,
    };
    parts.headers.insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
    Response::from_parts(parts, Body::from(body))
}

type Texture = RgbaImage;

/// One side of a block: `to` places its left top corner, the way right and the way down, all in the finished picture.
fn face(out: &mut RgbaImage, to: [f32; 6], dark: f32, at: impl Fn(f32, f32) -> Rgba<u8>) {
    let [a, b, c, d, x, y] = to;
    let turn = a * d - b * c;
    for (px, py, pixel) in out.enumerate_pixels_mut() {
        let (dx, dy) = (px as f32 + 0.5 - x, py as f32 + 0.5 - y);
        let (u, v) = ((dx * d - dy * c) / turn, (dy * a - dx * b) / turn);
        if (0. ..1.).contains(&u) && (0. ..1.).contains(&v) {
            let Rgba([r, g, b, alpha]) = at(u * 16., v * 16.);
            if alpha > 0 {
                let [r, g, b] = [r, g, b].map(|part| (f32::from(part) * (1. - dark)).round() as u8);
                *pixel = Rgba([r, g, b, 255]);
            }
        }
    }
}

/// A block the way it looks in the hand: its top and two of its sides.
fn cube(top: impl Fn(f32, f32) -> Rgba<u8>, side: impl Fn(f32, f32) -> Rgba<u8>) -> RgbaImage {
    let mut out = RgbaImage::new(96, 96);
    face(&mut out, [48., 24., -48., 24., 48., 0.], 0., top);
    face(&mut out, [48., 24., 0., 48., 0., 24.], 0.2, &side);
    face(&mut out, [48., -24., 0., 48., 48., 48.], 0.4, &side);
    out
}

/// The pixel at a place given in sixteenths of `wide`, which is how the game counts whatever the size of the picture.
fn pixel(texture: &Texture, wide: f32, x: f32, y: f32) -> Rgba<u8> {
    let unit = texture.width() as f32 / wide;
    *texture.get_pixel(((x * unit) as u32).min(texture.width() - 1), ((y * unit) as u32).min(texture.height() - 1))
}

/// Grass comes gray and is coloured by where it grows.
fn grass(Rgba([r, g, b, a]): Rgba<u8>) -> Rgba<u8> {
    let by = |part: u8, tint: u16| (u16::from(part) * tint / 255) as u8;
    Rgba([by(r, 0x91), by(g, 0xbd), by(b, 0x59), a])
}

fn png(picture: &RgbaImage) -> Option<String> {
    let mut out = Vec::new();
    picture.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(out)))
}

/// What the phone shows of the game: the four places as things in the hand, and the view behind them.
pub(super) fn phone(pack: &[u8]) -> Option<serde_json::Value> {
    let mut zip = zip::ZipArchive::new(Cursor::new(pack)).ok()?;
    let mut get = |name: &str| -> Option<DynamicImage> {
        let file = zip.by_name(&format!("assets/minecraft/textures/{name}.png")).ok()?;
        let mut data = Vec::new();
        file.take(16 * 1024 * 1024).read_to_end(&mut data).ok()?;
        read(&data)
    };
    let mut made = serde_json::Map::new();
    let mut add = |name: &str, picture: Option<String>| {
        if let Some(picture) = picture {
            made.insert(name.into(), picture.into());
        }
    };
    let mut texture = |name: &str| get(name).map(|picture| picture.to_rgba8());
    if let (Some(top), Some(side)) = (texture("block/grass_block_top"), texture("block/grass_block_side")) {
        let over = texture("block/grass_block_side_overlay");
        add("home", png(&cube(
            |u, v| grass(pixel(&top, 16., u, v)),
            |u, v| over.as_ref().map(|over| pixel(over, 16., u, v)).filter(|over| over[3] > 0).map_or_else(|| pixel(&side, 16., u, v), grass),
        )));
    }
    if let (Some(top), Some(side)) = (texture("block/jukebox_top"), texture("block/jukebox_side")) {
        add("mix", png(&cube(|u, v| pixel(&top, 16., u, v), |u, v| pixel(&side, 16., u, v))));
    }
    if let Some(chest) = texture("entity/chest/normal") {
        let share = 14. / 16.;
        add("library", png(&cube(
            |u, v| pixel(&chest, 64., 28. + u * share, v * share),
            // The sheet holds the chest upside down: the lid, the box below it and the lock on both.
            |u, v| match 16. - v {
                y if (8. ..12.).contains(&y) && (7. ..9.).contains(&u) => pixel(&chest, 64., u - 6., y - 7.),
                y if y < 11.4 => pixel(&chest, 64., 42. + u * share, 33. + y / 11.4 * 10.),
                y => pixel(&chest, 64., 42. + u * share, 14. + (y - 10.3) / 5.7 * 5.),
            },
        )));
    }
    for (name, from) in [("search", "item/compass_16"), ("heart", "gui/sprites/hud/heart/full")] {
        add(name, texture(from).and_then(|picture| png(&image::imageops::resize(&picture, 96, 96, FilterType::Nearest))));
    }
    if let Some(view) = get("gui/title/background/panorama_0").filter(|view| view.width() >= 256) {
        let mut out = Vec::new();
        let small = view.resize(1024, 1024, FilterType::Triangle).to_rgb8();
        if small.write_with_encoder(JpegEncoder::new_with_quality(&mut out, 82)).is_ok() {
            add("view", Some(format!("data:image/jpeg;base64,{}", STANDARD.encode(out))));
        }
    }
    (!made.is_empty()).then_some(serde_json::Value::Object(made))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const INKS: &str = "000000-555555-aaaaaa-ffffff";

    fn gradient(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let picture = RgbaImage::from_fn(width, height, |x, y| Rgba([(x * 255 / width) as u8, 40, 200 - (y * 200 / height) as u8, 255]));
        picture.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
        out
    }

    const LOOKS: [&str; 3] = ["look=pixel", "look=dither&inks=000000-555555-aaaaaa-ffffff", "look=tone&inks=000000-555555-aaaaaa-ffffff"];

    #[test]
    fn only_known_looks_are_drawn() {
        assert!(matches!(wanted("url=x"), Ok(None)));
        assert!(matches!(wanted("look=pixel"), Ok(Some(Look::Pixel))));
        assert!(matches!(wanted(&format!("look=dither&inks={INKS}")), Ok(Some(Look::Dither(_)))));
        for wrong in ["look=huge", "look=tone", "look=tone&inks=000000-ffffff", "look=dither&inks=00000g-555555-aaaaaa-ffffff", "look=tone&inks=é0000-555555-aaaaaa-ffffff"] {
            assert!(wanted(wrong).is_err(), "{wrong}");
        }
    }

    /// A still as YouTube makes them: `bar` lines of black, plain sides and a cover in the middle.
    fn still(width: u32, height: u32, bar: u32, sides: bool) -> Vec<u8> {
        let (high, mut out) = (height - 2 * bar, Vec::new());
        let left = (width - high) / 2;
        image::RgbImage::from_fn(width, height, |x, y| if y < bar || y >= height - bar { image::Rgb([0; 3]) } else if x >= left && x < left + high { image::Rgb([200, (x % 200) as u8, (y % 200) as u8]) } else if sides { image::Rgb([40, 60, 90]) } else { image::Rgb([(x % 250) as u8, 120, (y % 250) as u8]) })
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 90)).unwrap();
        out
    }

    #[test]
    fn stills_lose_their_bars_and_plain_sides() {
        let size = |bytes: Vec<u8>| unframed(&bytes).and_then(|bytes| read(&bytes)).map(|picture| (picture.width(), picture.height()));
        let near = |found: Option<(u32, u32)>, width: u32, height: u32| found.is_some_and(|(w, h)| w.abs_diff(width) <= 4 && h.abs_diff(height) <= 4);
        assert!(near(size(still(480, 360, 45, true)), 270, 270), "{:?}", size(still(480, 360, 45, true)));
        assert!(near(size(still(480, 360, 45, false)), 480, 270));
        assert!(near(size(still(1280, 720, 0, true)), 720, 720));
        assert_eq!((size(still(1280, 720, 0, false)), size(still(300, 300, 0, true)), unframed(b"no picture")), (None, None, None));
        let black = { let mut out = Vec::new(); image::RgbImage::new(480, 360).write_with_encoder(JpegEncoder::new_with_quality(&mut out, 90)).unwrap(); out };
        assert_eq!(size(black), None);
    }

    #[test]
    fn covers_come_back_square_in_pixels_or_in_the_given_colors() {
        let draw = |query: &str| read(&redraw(&gradient(200, 180), wanted(query).unwrap().unwrap()).unwrap().0).unwrap().to_rgb8();
        let pixels = draw("look=pixel");
        assert_eq!(pixels.dimensions(), (384, 384));
        assert_eq!(pixels.get_pixel(0, 0), pixels.get_pixel(11, 11));
        let inks: Vec<u8> = draw(&format!("look=dither&inks={INKS}")).pixels().map(|pixel| pixel[0]).collect();
        assert!(inks.iter().all(|ink| [0, 0x55, 0xaa, 0xff].contains(ink)));
        assert!(inks.contains(&0) && inks.contains(&0xff));
        assert_eq!(draw(&format!("look=tone&inks={INKS}")).dimensions(), (384, 384));
        assert!(redraw(b"not a picture", Look::Pixel).is_none());
    }

    /// Of 300 by 300, in the order of `LOOKS`.
    const SQUARES: [&str; 3] = ["b70a7deea5ad927e", "678fdc014fdd4b36", "559fb8013e1a4f72"];

    #[test]
    fn a_wide_or_high_picture_keeps_its_shape_and_a_square_one_stays_as_it_was() {
        let drawn = |width, height, look: &str| redraw(&gradient(width, height), wanted(look).unwrap().unwrap()).unwrap().0;
        for look in LOOKS {
            for ((width, height), size) in [((320, 200), (614, 384)), ((200, 320), (384, 614)), ((1200, 200), (1152, 384)), ((240, 200), (384, 384))] {
                let picture = read(&drawn(width, height, look)).unwrap();
                // A long one has twice the detail, which those in squares don't show in their size.
                let times = if look.starts_with("look=tone") && size.0 != size.1 { 2 } else { 1 };
                let off = picture.width().abs_diff(size.0 * times) + picture.height().abs_diff(size.1 * times);
                assert!(off <= 12 && picture.width().min(picture.height()) == 384 * times, "{look}: {width}x{height} became {}x{}", picture.width(), picture.height());
            }
        }
        // What phones have kept of square covers has to stay the same picture.
        let hashes = LOOKS.map(|look| hex::encode(&Sha256::digest(drawn(300, 300, look))[..8]));
        assert_eq!(hashes, SQUARES);
    }

    #[test]
    fn a_phone_gets_blocks_made_from_what_the_pack_has() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in ["block/jukebox_top", "block/jukebox_side", "entity/chest/normal"] {
            zip.start_file(format!("assets/minecraft/textures/{name}.png"), zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            let mut out = Vec::new();
            RgbaImage::from_pixel(64, 64, Rgba([200, 100, 50, 255])).write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
            zip.write_all(&out).unwrap();
        }
        let made = phone(&zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!(made.as_object().unwrap().keys().collect::<Vec<_>>(), ["library", "mix"]);
        let block = read(&STANDARD.decode(made["mix"].as_str().unwrap().split_once(',').unwrap().1).unwrap()).unwrap().to_rgba8();
        assert_eq!(block.get_pixel(48, 20), &Rgba([200, 100, 50, 255]), "the top");
        assert_eq!(block.get_pixel(70, 70), &Rgba([120, 60, 30, 255]), "the darker side");
        assert_eq!(block.get_pixel(0, 0)[3], 0, "nothing around it");
        assert!(phone(b"not a pack").is_none());
    }
}
