//! Apple Music / iTunes playlist exports (`playlistIo.ts`): "Export Playlist"
//! writes a tab separated .txt in UTF-16, or an .xml property list.

use std::collections::HashMap;

/// File bytes to text, UTF-16 with or without a byte order mark included.
pub fn decode(b: &[u8]) -> String {
    let wide = |b: &[u8], le: bool| {
        let u: Vec<u16> = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&u)
    };
    let s = match b {
        [0xff, 0xfe, rest @ ..] => wide(rest, true),
        [0xfe, 0xff, rest @ ..] => wide(rest, false),
        [a, 0, c, 0, ..] if *a != 0 && *c != 0 => wide(b, true),
        [0, a, 0, c, ..] if *a != 0 && *c != 0 => wide(b, false),
        _ => String::from_utf8_lossy(b).into_owned(),
    };
    s.strip_prefix('\u{feff}').map(String::from).unwrap_or(s)
}

pub fn is_plist(text: &str) -> bool {
    let s = text.trim_start();
    ["<?xml", "<!DOCTYPE plist", "<plist"].iter().any(|p| s.starts_with(p)) && s.contains("<plist")
}

enum Node {
    Text(String),
    List(Vec<Node>),
    Dict(HashMap<String, Node>),
}

impl Node {
    fn get(&self, k: &str) -> Option<&Node> {
        match self {
            Node::Dict(d) => d.get(k),
            _ => None,
        }
    }
    fn text(&self, k: &str) -> &str {
        match self.get(k) {
            Some(Node::Text(s)) => s.trim(),
            _ => "",
        }
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let c = end.and_then(|e| match &rest[1..e] {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "amp" => Some('&'),
            n => {
                let n = n.strip_prefix('#')?;
                let code = match n.strip_prefix('x') {
                    Some(h) => u32::from_str_radix(h, 16),
                    None => n.parse(),
                };
                code.ok().and_then(char::from_u32)
            }
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Just enough of a property list reader for these files.
fn read(xml: &str) -> Option<Node> {
    /// A container being filled, and the key waiting for its value.
    struct Open(Node, String);
    fn put(stack: &mut [Open], root: &mut Option<Node>, v: Node) {
        match stack.last_mut() {
            None => {
                root.get_or_insert(v);
            }
            Some(Open(Node::List(l), _)) => l.push(v),
            Some(Open(Node::Dict(d), key)) => {
                if !key.is_empty() {
                    d.insert(std::mem::take(key), v);
                }
            }
            Some(_) => {}
        }
    }
    let mut stack: Vec<Open> = vec![];
    let mut root = None;
    let mut rest = &xml[xml.find("<plist")?..];
    let mut text = "";
    while let Some(i) = rest.find('<') {
        text = if i > 0 { &rest[..i] } else { text };
        let end = i + rest[i..].find('>')?;
        let tag = &rest[i + 1..end];
        rest = &rest[end + 1..];
        let (close, empty) = (tag.starts_with('/'), tag.ends_with('/'));
        let name = tag.trim_matches('/').split_whitespace().next().unwrap_or("");
        match (name, close, empty) {
            ("plist", ..) => {}
            ("dict", false, true) => put(&mut stack, &mut root, Node::Dict(HashMap::new())),
            ("array", false, true) => put(&mut stack, &mut root, Node::List(vec![])),
            ("dict", false, false) => stack.push(Open(Node::Dict(HashMap::new()), String::new())),
            ("array", false, false) => stack.push(Open(Node::List(vec![]), String::new())),
            ("dict" | "array", true, _) => {
                if let Some(Open(n, _)) = stack.pop() {
                    put(&mut stack, &mut root, n);
                }
            }
            (n, false, true) => put(&mut stack, &mut root, Node::Text(if n == "true" { "1".into() } else { String::new() })),
            (_, false, false) => text = "",
            (n, true, _) => {
                let v = unescape(std::mem::take(&mut text));
                if n == "key" {
                    if let Some(Open(_, key)) = stack.last_mut() {
                        *key = v;
                    }
                } else {
                    put(&mut stack, &mut root, Node::Text(v));
                }
            }
        }
    }
    root
}

/// The playlists of an .xml export: name and "Artist - Title" lines.
pub fn playlists(xml: &str) -> Vec<(String, Vec<String>)> {
    let Some(root) = read(xml) else { return vec![] };
    let Some(Node::Dict(tracks)) = root.get("Tracks") else { return vec![] };
    let line = |t: &Node| {
        let (title, artist) = (t.text("Name"), t.text("Artist"));
        let song = !title.is_empty() && t.text("Podcast") != "1" && t.text("Movie") != "1";
        song.then(|| if artist.is_empty() { title.to_string() } else { format!("{artist} - {title}") })
    };
    let mut out = vec![];
    if let Some(Node::List(lists)) = root.get("Playlists") {
        for l in lists {
            // Built-in lists ("Library", "Downloaded"...) and folders aren't playlists.
            if l.text("Master") == "1" || l.get("Distinguished Kind").is_some() || l.text("Folder") == "1" {
                continue;
            }
            let Some(Node::List(items)) = l.get("Playlist Items") else { continue };
            let rows: Vec<String> = items.iter().filter_map(|i| tracks.get(i.text("Track ID"))).filter_map(line).collect();
            if !rows.is_empty() {
                let name = l.text("Name");
                out.push((if name.is_empty() { "Playlist".into() } else { name.to_string() }, rows));
            }
        }
    }
    if out.is_empty() {
        let mut all: Vec<(u64, String)> = tracks.iter().filter_map(|(id, t)| Some((id.parse().unwrap_or(0), line(t)?))).collect();
        all.sort();
        if !all.is_empty() {
            out.push(("Apple Music".into(), all.into_iter().map(|x| x.1).collect()));
        }
    }
    out
}

/// A shared Apple Music playlist or album link.
pub fn is_link(text: &str) -> bool {
    let s = text.trim();
    s.strip_prefix("https://music.apple.com/")
        .is_some_and(|p| !s.contains(char::is_whitespace) && ["playlist/", "album/"].iter().any(|k| p.starts_with(k) || p.contains(&format!("/{k}"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::parse_import;

    #[test]
    fn utf16_txt_export() {
        let txt = "Name\tArtist\tAlbum\rDragostea Din Tei\tO-Zone\tDiscO-Zone\rBlue (12\" mix)\tȘtefan & Co\tX\rLast\tC\tY\r";
        let le: Vec<u8> = txt.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = "\u{feff}".encode_utf16().chain(txt.encode_utf16()).flat_map(u16::to_be_bytes).collect();
        for b in [le, be, txt.as_bytes().to_vec()] {
            let rows = parse_import(&decode(&b));
            let got: Vec<(&str, &str)> = rows.iter().map(|r| (r.title.as_str(), r.artist.as_str())).collect();
            assert_eq!(got, [("Dragostea Din Tei", "O-Zone"), ("Blue (12\" mix)", "Ștefan & Co"), ("Last", "C")]);
        }
    }

    #[test]
    fn xml_export() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>Tracks</key><dict>
<key>101</key><dict><key>Name</key><string>Rock &#38; Roll</string><key>Artist</key><string>A &amp; B</string></dict>
<key>102</key><dict><key>Name</key><string>Two</string><key>Compilation</key><true/><key>Artist</key><string>C</string></dict>
<key>103</key><dict><key>Name</key><string>Ep 1</string><key>Podcast</key><true/></dict>
<key>104</key><dict><key>Name</key><string>Solo</string><key>Artist</key><string></string></dict></dict>
<key>Playlists</key><array>
<dict><key>Name</key><string>Library</string><key>Master</key><true/><key>Playlist Items</key><array><dict><key>Track ID</key><integer>101</integer></dict></array></dict>
<dict><key>Name</key><string>Chill</string><key>Playlist Items</key><array>
<dict><key>Track ID</key><integer>102</integer></dict><dict><key>Track ID</key><integer>101</integer></dict><dict><key>Track ID</key><integer>103</integer></dict><dict><key>Track ID</key><integer>104</integer></dict></array></dict>
<dict><key>Name</key><string>Empty</string></dict></array></dict></plist>"#;
        assert!(is_plist(xml) && !is_plist("Artist - Title"));
        let want = vec![("Chill".to_string(), vec!["C - Two".to_string(), "A & B - Rock & Roll".into(), "Solo".into()])];
        assert_eq!(playlists(xml), want);
        assert!(playlists("<plist><dict></dict></plist>").is_empty());
        assert!(playlists("<plist><dict><key>Tracks").is_empty());
    }

    #[test]
    fn links() {
        assert!(is_link(" https://music.apple.com/ro/playlist/chill/pl.u-abc "));
        assert!(is_link("https://music.apple.com/ro/album/x/123?i=4"));
        assert!(!is_link("https://music.apple.com/ro/artist/x/1"));
        assert!(!is_link("https://open.spotify.com/playlist/x"));
    }
}
