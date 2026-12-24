//! Pictures to share: a few lines of the lyrics over the cover's colours, and
//! the Wrapped summary. Drawn as SVG and rendered here, so what is saved looks
//! the same everywhere and no window has to be screenshotted.

use std::fmt::Write;
use std::sync::{Arc, OnceLock};

use resvg::{tiny_skia, usvg};

pub const STORY: (u32, u32) = (1080, 1920);
pub const SQUARE: (u32, u32) = (1080, 1080);
/// Lyric lines that fit and still read well.
pub const MAX_LINES: usize = 6;

pub struct Song {
    pub title: String,
    pub artists: String,
    /// Cover image file, any format `image` reads.
    pub cover: Option<Vec<u8>>,
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for f in [
            &include_bytes!("fonts/Inter-500.ttf")[..],
            include_bytes!("fonts/Inter-700.ttf"),
            include_bytes!("fonts/Inter-800.ttf"),
        ] {
            db.load_font_data(f.to_vec());
        }
        // For everything Inter has no letters for: Korean, Japanese, emoji...
        db.load_system_fonts();
        Arc::new(db)
    })
    .clone()
}

fn options() -> usvg::Options<'static> {
    usvg::Options { fontdb: fonts(), font_family: "Inter".into(), ..Default::default() }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Widths of `words` at 100px, as they will really be drawn (fallback fonts
/// included).
fn widths(words: &[&str], weight: u32) -> Vec<f32> {
    // Each between two bars, because trailing space isn't measured and a blank
    // word would vanish.
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">"#);
    let node = |svg: &mut String, id: &str, text: &str| {
        let _ = write!(svg, r#"<text id="{id}" font-family="Inter" font-weight="{weight}" font-size="100">{}</text>"#, esc(text));
    };
    for (i, w) in words.iter().enumerate() {
        node(&mut svg, &format!("w{i}"), &format!("|{w}|"));
    }
    node(&mut svg, "bars", "||");
    svg.push_str("</svg>");
    let Ok(tree) = usvg::Tree::from_str(&svg, &options()) else { return vec![0.; words.len()] };
    let width = |id: &str| tree.node_by_id(id).map(|n| n.bounding_box().width()).unwrap_or(0.);
    let bars = width("bars");
    (0..words.len()).map(|i| (width(&format!("w{i}")) - bars).max(0.)).collect()
}

/// Breaks each line into rows no wider than `max` at `size` px. Words that are
/// too long on their own (or text without spaces) are cut between letters.
fn wrap(line: &str, size: f32, max: f32, weight: u32) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let words: Vec<&str> = line.split_whitespace().collect();
    let w = widths(&words, weight);
    let (k, space) = (size / 100., 27.);
    let mut rows: Vec<String> = vec![];
    let (mut row, mut used) = (String::new(), 0f32);
    for (word, ww) in words.iter().zip(w) {
        let gap = if row.is_empty() { 0. } else { space };
        if (used + gap + ww) * k <= max {
            if gap > 0. {
                row.push(' ');
            }
            row.push_str(word);
            used += gap + ww;
            continue;
        }
        if !row.is_empty() {
            rows.push(std::mem::take(&mut row));
            used = 0.;
        }
        if ww * k <= max {
            row = word.to_string();
            used = ww;
            continue;
        }
        let letters: Vec<&str> = word.graphemes(true).collect();
        for (l, lw) in letters.iter().zip(widths(&letters, weight)) {
            if (used + lw) * k > max && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0.;
            }
            row.push_str(l);
            used += lw;
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

/// One row, cut with an ellipsis when it doesn't fit.
fn fit(text: &str, size: f32, max: f32, weight: u32) -> String {
    let rows = wrap(text, size, max, weight);
    match rows.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, ..] => {
            let short = wrap(text, size, max - size * 0.9, weight).into_iter().next().unwrap_or_else(|| first.clone());
            format!("{}…", short.trim_end_matches([',', '.', '-', ' ']))
        }
    }
}

fn text(svg: &mut String, x: f32, y: f32, size: f32, weight: u32, opacity: f32, extra: &str, s: &str) {
    let _ = write!(
        svg,
        r##"<text x="{x:.1}" y="{y:.1}" font-family="Inter" font-size="{size:.1}" font-weight="{weight}" fill="#fff" fill-opacity="{opacity}" {extra}>{}</text>"##,
        esc(s)
    );
}

/// The cover, squared and rounded, as an SVG image element.
fn picture(svg: &mut String, id: &str, png: &[u8], x: f32, y: f32, size: f32, radius: f32) {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let _ = write!(
        svg,
        r##"<clipPath id="{id}"><rect x="{x}" y="{y}" width="{size}" height="{size}" rx="{radius}"/></clipPath><image x="{x}" y="{y}" width="{size}" height="{size}" preserveAspectRatio="xMidYMid slice" clip-path="url(#{id})" href="data:image/png;base64,{b64}"/><rect x="{x}" y="{y}" width="{size}" height="{size}" rx="{radius}" fill="none" stroke="#fff" stroke-opacity=".14" stroke-width="2"/>"##
    );
}

/// The cover cut to a square PNG (`image` may know formats resvg doesn't).
fn square_png(bytes: &[u8], px: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let s = img.width().min(img.height());
    let img = img.crop_imm((img.width() - s) / 2, (img.height() - s) / 2, s, s).resize_exact(px, px, image::imageops::FilterType::CatmullRom);
    let mut out = std::io::Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// The cover shrunk to a few points, bright ones pulled down.
fn small(cover: Option<&[u8]>, w: u32, h: u32) -> image::RgbImage {
    use image::imageops::{resize, FilterType};
    let mut small = match cover.and_then(|b| image::load_from_memory(b).ok()) {
        Some(i) => resize(&i.to_rgb8(), w, h, FilterType::Triangle),
        None => image::RgbImage::from_fn(w, h, |_, y| image::Rgb([210 - y as u8 * 18, 130 - y as u8 * 12, 60])),
    };
    for p in small.pixels_mut() {
        let l = (0.3 * p[0] as f32 + 0.59 * p[1] as f32 + 0.11 * p[2] as f32).max(1.);
        // Bright covers are pulled down a lot, dark ones lifted a little.
        let to = (l * 0.55).clamp(26., 72.);
        for c in &mut p.0 {
            let v = l + (*c as f32 - l) * 1.25;
            *c = (v * to / l).clamp(0., 255.) as u8;
        }
    }
    small
}

/// The cover's colours, stretched out and darkened enough for white text.
fn backdrop(cover: Option<&[u8]>, w: u32, h: u32) -> Option<tiny_skia::Pixmap> {
    use image::imageops::{resize, FilterType};
    let small = small(cover, 5, 7);
    let big = resize(&small, w / 8, h / 8, FilterType::CatmullRom);
    let big = resize(&big, w, h, FilterType::Triangle);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for (x, y, p) in big.enumerate_pixels() {
        // A little darker to the bottom, and noise so the gradient has no bands.
        let shade = 1. - 0.28 * y as f32 / h as f32;
        let n = ((x.wrapping_mul(1973) ^ y.wrapping_mul(9277)).wrapping_mul(26699) >> 7 & 3) as f32 - 1.5;
        rgba.extend(p.0.map(|c| (c as f32 * shade + n).clamp(0., 255.) as u8));
        rgba.push(255);
    }
    tiny_skia::Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(w, h)?)
}

fn finish(body: &str, cover: Option<&[u8]>, (w, h): (u32, u32)) -> Option<Vec<u8>> {
    let mut svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{body}"##);
    // The name, small, bottom left.
    let y = h as f32 - 84.;
    picture(&mut svg, "logo", LOGO, 84., y - 34., 46., 11.);
    text(&mut svg, 146., y, 32., 700, 0.8, "", "Tarn");
    svg.push_str("</svg>");
    let tree = usvg::Tree::from_str(&svg, &options()).ok()?;
    let mut map = backdrop(cover, w, h)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut map.as_mut());
    map.encode_png().ok()
}

const LOGO: &[u8] = include_bytes!("../../../../public/logo.png");

/// The lyrics picture as a PNG.
pub fn lyrics(song: &Song, lines: &[String], size: (u32, u32)) -> Option<Vec<u8>> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let max = w - 2. * 84.;
    let lines: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).take(MAX_LINES).collect();
    // Biggest size at which everything fits.
    let room = h - if size == STORY { 760. } else { 400. };
    let (mut fs, mut rows) = (0., vec![]);
    for s in [92., 82., 72., 64., 56., 49., 43., 38.] {
        fs = s;
        rows = lines.iter().map(|l| wrap(l, s, max, 800)).collect::<Vec<_>>();
        let n: usize = rows.iter().map(Vec::len).sum();
        if n as f32 * s * 1.2 + rows.len().saturating_sub(1) as f32 * s * 0.34 <= room && n <= if size == STORY { 12 } else { 8 } {
            break;
        }
    }
    let n: usize = rows.iter().map(Vec::len).sum();
    let block = n as f32 * fs * 1.2 + rows.len().saturating_sub(1) as f32 * fs * 0.34;
    let art = 136.;
    let total = art + 64. + block;
    let mut y = ((h - 90. - total) / 2.).max(84.);
    let mut svg = String::new();
    let cover = song.cover.as_deref().and_then(|c| square_png(c, 272));
    let tx = match &cover {
        Some(c) => {
            picture(&mut svg, "art", c, 84., y, art, 18.);
            84. + art + 30.
        }
        None => 84.,
    };
    text(&mut svg, tx, y + 60., 42., 700, 1., "", &fit(&song.title, 42., w - 84. - tx, 700));
    text(&mut svg, tx, y + 108., 33., 500, 0.75, "", &fit(&song.artists, 33., w - 84. - tx, 500));
    y += art + 64. + fs * 0.92;
    for (i, l) in rows.iter().enumerate() {
        if i > 0 {
            y += fs * 0.34;
        }
        for r in l {
            text(&mut svg, 84., y, fs, 800, 1., &format!(r#"letter-spacing="{:.2}""#, -0.015 * fs), r);
            y += fs * 1.2;
        }
    }
    finish(&svg, song.cover.as_deref(), size)
}

/// The top of a clip: cover, title and artists, and the name at the bottom, on
/// nothing.
pub fn header(song: &Song, size: (u32, u32), y: f32, art: f32) -> Option<tiny_skia::Pixmap> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let mut svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"##);
    let tx = match song.cover.as_deref().and_then(|c| square_png(c, art as u32 * 2)) {
        Some(c) => {
            picture(&mut svg, "art", &c, 84., y, art, 22.);
            84. + art + 36.
        }
        None => 84.,
    };
    let mid = y + art / 2.;
    text(&mut svg, tx, mid - 6., 50., 700, 1., "", &fit(&song.title, 50., w - 84. - tx, 700));
    text(&mut svg, tx, mid + 48., 38., 500, 0.75, "", &fit(&song.artists, 38., w - 84. - tx, 500));
    let low = h - if size == STORY { 250. } else { 60. };
    picture(&mut svg, "logo", LOGO, 84., low - 34., 46., 11.);
    text(&mut svg, 146., low, 32., 700, 0.8, "", "Tarn");
    svg.push_str("</svg>");
    let tree = usvg::Tree::from_str(&svg, &options()).ok()?;
    let mut map = tiny_skia::Pixmap::new(size.0, size.1)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut map.as_mut());
    Some(map)
}

/// A line of lyrics broken into rows, each drawn in white on nothing (1080
/// wide, the text at 84), with where each of its letters ends.
pub fn text_rows(line: &str, size: f32, max: f32) -> Option<Vec<(tiny_skia::Pixmap, Vec<f32>)>> {
    let h = (size * 1.45).ceil() as u32;
    let mut out = vec![];
    for r in wrap(line, size, max, 800) {
        let mut svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1080" height="{h}" viewBox="0 0 1080 {h}">"##);
        text(&mut svg, 84., size * 1.02, size, 800, 1., &format!(r#"letter-spacing="{:.2}""#, -0.015 * size), &r);
        svg.push_str("</svg>");
        let tree = usvg::Tree::from_str(&svg, &options()).ok()?;
        let mut map = tiny_skia::Pixmap::new(1080, h)?;
        resvg::render(&tree, tiny_skia::Transform::default(), &mut map.as_mut());
        // Whole beginnings are measured, so that pairs of letters count.
        let mut starts: Vec<&str> = vec![];
        for (i, c) in r.char_indices() {
            if !c.is_whitespace() {
                starts.push(&r[..i + c.len_utf8()]);
            }
        }
        let k = size / 100.;
        let ends = widths(&starts, 800).iter().zip(&starts).map(|(w, s)| (w - 1.5 * s.chars().count() as f32) * k).collect();
        out.push((map, ends));
    }
    Some(out)
}

/// The cover's colours as a few points, dark enough for white text.
pub fn colours(cover: Option<&[u8]>, w: u32, h: u32) -> Vec<[u8; 3]> {
    small(cover, w, h).pixels().map(|p| p.0).collect()
}

/// What the Wrapped picture says, already translated.
pub struct Recap {
    pub title: String,
    pub minutes: String,
    pub minutes_label: String,
    pub artists_label: String,
    pub artists: Vec<String>,
    pub songs_label: String,
    pub songs: Vec<String>,
    /// "Night owl".
    pub persona: String,
    /// The top artist or song.
    pub cover: Option<Vec<u8>>,
}

/// The Wrapped summary as a PNG, story sized.
pub fn recap(r: &Recap) -> Option<Vec<u8>> {
    let (w, _) = (STORY.0 as f32, STORY.1);
    let max = w - 2. * 84.;
    let mut svg = String::new();
    text(&mut svg, 84., 210., 64., 800, 1., "", &fit(&r.title, 64., max, 800));
    let mut y = 270.;
    if let Some(c) = r.cover.as_deref().and_then(|c| square_png(c, 760)) {
        picture(&mut svg, "art", &c, 84., y, 380., 30.);
        text(&mut svg, 510., y + 190., 104., 800, 1., "", &fit(&r.minutes, 104., w - 84. - 510., 800));
        text(&mut svg, 514., y + 246., 38., 500, 0.8, "", &r.minutes_label);
        text(&mut svg, 514., y + 340., 38., 700, 0.95, "", &fit(&r.persona, 38., w - 84. - 514., 700));
        y += 380.;
    } else {
        text(&mut svg, 84., y + 150., 150., 800, 1., "", &r.minutes);
        text(&mut svg, 90., y + 210., 40., 500, 0.8, "", &format!("{} · {}", r.minutes_label, r.persona));
        y += 230.;
    }
    for (label, list) in [(&r.artists_label, &r.artists), (&r.songs_label, &r.songs)] {
        if list.is_empty() {
            continue;
        }
        y += 96.;
        text(&mut svg, 84., y, 32., 700, 0.7, "", label);
        y += 22.;
        for (i, s) in list.iter().take(5).enumerate() {
            y += 64.;
            text(&mut svg, 84., y, 44., 800, 0.5, "", &(i + 1).to_string());
            text(&mut svg, 142., y, 44., 700, 1., "", &fit(s, 44., max - 58., 700));
        }
    }
    finish(&svg, r.cover.as_deref(), STORY)
}

/// "Artist - Title" as a file name.
pub fn file_name(s: &str) -> String {
    let clean: String = s.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { ' ' } else { c }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = clean.trim_matches(['.', ' ']).chars().take(80).collect();
    format!("{}.png", if short.is_empty() { "Tarn" } else { short.trim_end() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dims(png: &[u8]) -> (u32, u32) {
        let i = image::load_from_memory(png).unwrap();
        (i.width(), i.height())
    }

    #[test]
    fn wraps_to_the_width() {
        let rows = wrap("one two three four five six seven eight nine ten", 80., 500., 800);
        assert!(rows.len() > 2);
        assert_eq!(rows.join(" "), "one two three four five six seven eight nine ten");
        for r in &rows {
            assert!(widths(&[r], 800)[0] * 0.8 <= 510., "{r}");
        }
        // No spaces to break at.
        let rows = wrap(&"a".repeat(80), 80., 500., 800);
        assert!(rows.len() > 3 && rows.concat().len() == 80);
        assert!(wrap("   ", 80., 500., 800).is_empty());
        assert!(fit("a title that goes on for much too long to fit", 42., 300., 700).ends_with('…'));
        assert_eq!(fit("Short", 42., 300., 700), "Short");
    }

    #[test]
    fn draws_both_shapes() {
        let mut cover = std::io::Cursor::new(vec![]);
        image::RgbImage::from_fn(90, 60, |x, _| image::Rgb([x as u8 * 2, 80, 160])).write_to(&mut cover, image::ImageFormat::Png).unwrap();
        let song = Song { title: "A <b> & \"C\"".into(), artists: "D & E".into(), cover: Some(cover.into_inner()) };
        let lines: Vec<String> = (0..9).map(|i| format!("Line number {i} <with> & signs in it")).collect();
        assert_eq!(dims(&lyrics(&song, &lines, STORY).unwrap()), STORY);
        assert_eq!(dims(&lyrics(&song, &lines[..1], SQUARE).unwrap()), SQUARE);
        // A cover that isn't an image, and nothing chosen.
        assert!(lyrics(&Song { cover: Some(vec![1, 2, 3]), ..song }, &[], SQUARE).is_some());
    }

    #[test]
    fn safe_file_names() {
        assert_eq!(file_name("AC/DC - Who: Me?"), "AC DC - Who Me.png");
        assert_eq!(file_name("..."), "Tarn.png");
        assert!(file_name(&"x".repeat(300)).len() < 100);
    }
}
