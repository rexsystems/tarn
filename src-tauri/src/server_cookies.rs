//! Turn a browser cookie export into the Cookie header Tarn stores, for the
//! browser version's sign-in. Accepts a Netscape cookies.txt, a JSON array
//! (EditThisCookie / Cookie-Editor style) or a raw `Cookie:` header. Only
//! cookies music.youtube.com would receive are kept.

use std::collections::BTreeMap;

fn for_music(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches("#HttpOnly_").trim_start_matches('.');
    d == "youtube.com" || d == "music.youtube.com"
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b'=' | b','))
}

fn valid_value(v: &str) -> bool {
    v.bytes().all(|b| b.is_ascii_graphic() && b != b';')
}

fn join(map: BTreeMap<String, (u8, String)>) -> Option<String> {
    if map.is_empty() {
        return None;
    }
    Some(
        map.into_iter()
            .map(|(k, (_, v))| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

/// Domain match quality: music.youtube.com beats .youtube.com for a name
/// both define.
fn rank(domain: &str) -> u8 {
    if domain.trim_start_matches("#HttpOnly_").trim_start_matches('.') == "music.youtube.com" {
        2
    } else {
        1
    }
}

fn put(map: &mut BTreeMap<String, (u8, String)>, domain: &str, name: &str, value: &str) {
    if !for_music(domain) || !valid_name(name) || !valid_value(value) {
        return;
    }
    let r = rank(domain);
    match map.get(name) {
        Some((old, _)) if *old > r => {}
        _ => {
            map.insert(name.to_string(), (r, value.to_string()));
        }
    }
}

pub fn to_header(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut map = BTreeMap::new();

    if text.starts_with('[') || text.starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let list = match v {
            serde_json::Value::Array(a) => a,
            serde_json::Value::Object(o) => o
                .get("cookies")
                .and_then(|c| c.as_array().cloned())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for c in list {
            let get = |k: &str| c.get(k).and_then(|x| x.as_str()).unwrap_or("");
            put(&mut map, get("domain"), get("name"), get("value"));
        }
        return join(map);
    }

    if text.contains('\t') {
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || (line.starts_with('#') && !line.starts_with("#HttpOnly_")) {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() >= 7 {
                put(&mut map, f[0], f[5], f[6]);
            }
        }
        return join(map);
    }

    // Raw header: trust the user that it's for music.youtube.com.
    let raw = text
        .strip_prefix("Cookie:")
        .or_else(|| text.strip_prefix("cookie:"))
        .unwrap_or(text);
    for kv in raw.split(';') {
        if let Some((k, v)) = kv.trim().split_once('=') {
            put(&mut map, "music.youtube.com", k.trim(), v.trim());
        }
    }
    join(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netscape_keeps_youtube_only() {
        let txt = "# Netscape HTTP Cookie File\n\
            .youtube.com\tTRUE\t/\tTRUE\t0\tSID\tabc\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PSID\tdef\n\
            .google.com\tTRUE\t/\tTRUE\t0\tNID\tzzz\n";
        let h = to_header(txt).unwrap();
        assert!(h.contains("SID=abc"));
        assert!(h.contains("__Secure-3PSID=def"));
        assert!(!h.contains("NID"));
    }

    #[test]
    fn raw_header_and_json() {
        assert_eq!(to_header("Cookie: A=1; B=2").as_deref(), Some("A=1; B=2"));
        let j = r#"[{"domain":".youtube.com","name":"SID","value":"x"},{"domain":"accounts.google.com","name":"LSID","value":"y"}]"#;
        assert_eq!(to_header(j).as_deref(), Some("SID=x"));
    }
}
