#![allow(clippy::items_after_test_module)]
//! Session cookie storage and YouTube auth helpers.
//! Cookie values are never written to logs.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use sha1::{Digest, Sha1};
use zeroize::Zeroize;

const SERVICE: &str = "app.tarn.desktop";
const ACCOUNT: &str = "ytm-session";
const ORIGIN: &str = "https://music.youtube.com";

/// A single cookie, values treated as secret.
#[derive(Clone)]
pub struct CookieRec {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub expires: Option<u64>,
}

impl std::fmt::Debug for CookieRec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieRec")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("secure", &self.secure)
            .finish()
    }
}

impl Drop for CookieRec {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

/// Names only - safe to print or put in a test report.
pub fn cookie_names(cookies: &[CookieRec]) -> Vec<String> {
    cookies.iter().map(|c| c.name.clone()).collect()
}

pub fn is_youtube_related(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d.is_empty()
        || d == "youtube.com"
        || d.ends_with(".youtube.com")
        || d == "google.com"
        || d.ends_with(".google.com")
        || d == "youtube-nocookie.com"
        || d.ends_with(".youtube-nocookie.com")
        || d == "gstatic.com"
        || d.ends_with(".gstatic.com")
        || d == "ytimg.com"
        || d.ends_with(".ytimg.com")
}

fn is_youtube_cookie_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "youtube.com"
        || d.ends_with(".youtube.com")
        || d == "music.youtube.com"
        || d.ends_with(".music.youtube.com")
}

pub fn session_ready_from_cookies(cookies: &[CookieRec]) -> bool {
    let has = |n: &str| cookies.iter().any(|c| c.name == n && !c.value.is_empty());
    has("SAPISID")
        || has("__Secure-3PAPISID")
        || has("__Secure-1PAPISID")
        || has("__Secure-1PSID")
        || has("__Secure-3PSID")
}

/// True when SAPISID + SID-family cookies exist on a *.youtube.com domain.
/// Google.com twins alone make account_menu return the guest "Settings" menu.
pub fn session_youtube_bound(cookies: &[CookieRec]) -> bool {
    let has_yt = |n: &str| {
        cookies
            .iter()
            .any(|c| c.name == n && !c.value.is_empty() && is_youtube_cookie_domain(&c.domain))
    };
    let sapi = has_yt("SAPISID") || has_yt("__Secure-3PAPISID") || has_yt("__Secure-1PAPISID");
    let sid =
        has_yt("__Secure-1PSID") || has_yt("__Secure-3PSID") || has_yt("SID") || has_yt("LOGIN_INFO");
    sapi && sid
}

/// A session we trust enough to close the login window: a SAPISID
/// (for SAPISIDHASH) and a SID-family cookie on *.youtube.com.
pub fn session_complete_from_cookies(cookies: &[CookieRec]) -> bool {
    session_youtube_bound(cookies)
}

pub fn session_ready_from_header(header: &str) -> bool {
    header.contains("SAPISID=")
        || header.contains("__Secure-3PAPISID=")
        || header.contains("__Secure-1PAPISID=")
        || header.contains("__Secure-1PSID=")
        || header.contains("__Secure-3PSID=")
}

pub fn session_complete_from_header(header: &str) -> bool {
    let sapi = header.contains("SAPISID=")
        || header.contains("__Secure-3PAPISID=")
        || header.contains("__Secure-1PAPISID=");
    let sid = header.contains("__Secure-1PSID=")
        || header.contains("__Secure-3PSID=")
        || header.contains("LOGIN_INFO=")
        || header.contains("SID=");
    sapi && sid
}

/// Cookie *names* only, from a Cookie request header.
pub fn header_cookie_names(header: &str) -> Vec<String> {
    let mut names = Vec::new();
    for part in header.split(';') {
        if let Some((k, _)) = part.split_once('=') {
            let k = k.trim();
            if !k.is_empty() {
                names.push(k.to_string());
            }
        }
    }
    names
}

/// Merge a `Set-Cookie` response value into an existing Cookie header.
/// Used so rotating SIDCC / __Secure-3PSIDCC stay fresh.
pub fn merge_set_cookie(header: &str, set_cookie: &str) -> String {
    let Some((nv, _)) = set_cookie.split_once(';').map(|(a, b)| (a, Some(b))).or_else(|| {
        set_cookie.split_once('=').map(|_| (set_cookie, None))
    }) else {
        return header.to_string();
    };
    let nv = nv.trim();
    let Some((name, _)) = nv.split_once('=') else {
        return header.to_string();
    };
    let name = name.trim();
    // An empty value is a deletion (Max-Age=0); never blank a live cookie.
    if name.is_empty() || nv.split_once('=').is_some_and(|(_, v)| v.trim().is_empty()) {
        return header.to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut replaced = false;
    for part in header.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((k, _)) = part.split_once('=') {
            if k.trim() == name {
                parts.push(nv.to_string());
                replaced = true;
                continue;
            }
        }
        parts.push(part.to_string());
    }
    if !replaced {
        parts.push(nv.to_string());
    }
    parts.join("; ")
}

/// Prefer music/youtube domains over google.com when the jar has duplicates.
/// SAPISIDHASH for music.youtube.com must use the .youtube.com SAPISID; the
/// .google.com twin silently fails auth and account_menu returns the
/// "Get Music Premium" promo instead of the real profile.
fn cookie_domain_rank(domain: &str) -> u8 {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    if d == "music.youtube.com" || d.ends_with(".music.youtube.com") {
        3
    } else if d == "youtube.com" || d.ends_with(".youtube.com") {
        2
    } else if d == "google.com" || d.ends_with(".google.com") {
        1
    } else {
        0
    }
}

/// Cookie request header (`Name=Value; Name2=Value2`).
pub fn to_header(cookies: &[CookieRec]) -> String {
    let mut best: std::collections::HashMap<String, &CookieRec> =
        std::collections::HashMap::new();
    for c in cookies {
        if !is_youtube_related(&c.domain) || c.name.is_empty() {
            continue;
        }
        match best.get(&c.name) {
            None => {
                best.insert(c.name.clone(), c);
            }
            Some(prev) => {
                if cookie_domain_rank(&c.domain) > cookie_domain_rank(&prev.domain) {
                    best.insert(c.name.clone(), c);
                }
            }
        }
    }
    // Stable-ish order: keep first-seen name order from the input list.
    let mut parts = Vec::new();
    let mut emitted = std::collections::HashSet::new();
    for c in cookies {
        if !emitted.insert(c.name.clone()) {
            continue;
        }
        if let Some(rec) = best.get(&c.name) {
            parts.push(format!("{}={}", rec.name, rec.value));
        }
    }
    parts.join("; ")
}

/// Netscape HTTP cookie file (for yt-dlp `--cookies`).
pub fn to_netscape(cookies: &[CookieRec]) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n# Generated by Tarn. Do not share.\n");
    for c in cookies {
        if !is_youtube_related(&c.domain) || c.name.is_empty() {
            continue;
        }
        let domain = if c.domain.is_empty() {
            ".youtube.com"
        } else if c.domain.starts_with('.') {
            &c.domain
        } else {
            // host-only vs subdomain: prefix a dot for google/youtube
            // Netscape: leading dot means include subdomains.
            &c.domain
        };
        let include_sub = domain.starts_with('.');
        let domain_out = if include_sub {
            domain.to_string()
        } else if domain.starts_with("youtube.") || domain.starts_with("google.")
            || domain.ends_with(".youtube.com")
            || domain.ends_with(".google.com")
            || domain == "youtube.com"
            || domain == "google.com"
        {
            format!(".{domain}")
        } else {
            domain.to_string()
        };
        let flag = if domain_out.starts_with('.') { "TRUE" } else { "FALSE" };
        let path = if c.path.is_empty() { "/" } else { &c.path };
        let secure = if c.secure { "TRUE" } else { "FALSE" };
        let exp = c.expires.unwrap_or(0);
        // tab-separated, no leading comment
        let line = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            domain_out, flag, path, secure, exp, c.name, c.value
        );
        out.push_str(&line);
    }
    out
}

pub fn sapisid_from_header(header: &str) -> Option<String> {
    for key in ["__Secure-3PAPISID", "__Secure-1PAPISID", "SAPISID"] {
        if let Some(v) = header_value(header, key) {
            return Some(v);
        }
    }
    None
}

pub fn header_value(header: &str, name: &str) -> Option<String> {
    for part in header.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// YouTube `PREF` cookie carries the account's `hl` / `gl` (e.g. `hl=ro&gl=RO`).
pub fn locale_from_pref(header: &str) -> Option<(String, String)> {
    let pref = header_value(header, "PREF")?;
    let mut hl = None;
    let mut gl = None;
    for part in pref.split('&') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            match k.trim() {
                "hl" => hl = Some(v.to_string()),
                "gl" => gl = Some(v.to_string()),
                _ => {}
            }
        }
    }
    match (hl, gl) {
        (Some(h), Some(g)) => Some((h, g)),
        (Some(h), None) => Some((h, "US".into())),
        _ => None,
    }
}


/// `(timestamp, Authorization header value)` e.g. `SAPISIDHASH 123_abc`.
pub fn sapisidhash(sapisid: &str, origin: &str, timestamp: u64) -> String {
    sapisid_auth_scheme("SAPISIDHASH", sapisid, origin, timestamp)
}

fn sapisid_auth_scheme(scheme: &str, sid: &str, origin: &str, timestamp: u64) -> String {
    let mut hasher = Sha1::new();
    hasher.update(format!("{timestamp} {sid} {origin}").as_bytes());
    let digest = hasher.finalize();
    format!("{scheme} {timestamp}_{}", hex::encode(digest))
}

/// Authorization header the YouTube web client sends: SAPISIDHASH plus the
/// first- and third-party variants (from `__Secure-1PAPISID` /
/// `__Secure-3PAPISID`) when those cookies exist. Some accounts are refused
/// with SAPISIDHASH alone.
pub fn authorization_for(header: &str, origin: &str, timestamp: u64) -> Option<String> {
    let sap = sapisid_from_header(header)?;
    let mut out = sapisidhash(&sap, origin, timestamp);
    for (cookie, label) in [("__Secure-1PAPISID", "SAPISID1PHASH"), ("__Secure-3PAPISID", "SAPISID3PHASH")] {
        if let Some(v) = header_value(header, cookie) {
            let mut hasher = Sha1::new();
            hasher.update(format!("{timestamp} {v} {origin}").as_bytes());
            out.push_str(&format!(" {label} {timestamp}_{}", hex::encode(hasher.finalize())));
        }
    }
    Some(out)
}

pub fn authorization_now(header: &str) -> Option<String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    authorization_for(header, ORIGIN, ts)
}

pub fn sapisidhash_now(sapisid: &str) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    sapisidhash(sapisid, ORIGIN, ts)
}


/// Encrypted / keyring session store. Never logs cookie values.
pub struct SessionStore {
    data_dir: PathBuf,
}

impl SessionStore {
    pub fn new() -> Result<Self> {
        let data_dir = dirs::data_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("tarn");
        fs::create_dir_all(&data_dir)?;
        restrict_mode(&data_dir, 0o700);
        Ok(Self { data_dir })
    }

    pub fn save(&self, cookie_header: &str) -> Result<StoreKind> {
        if cookie_header.is_empty() {
            return Err(anyhow!("empty session"));
        }
        // Always write the encrypted file so a Windows keyring glitch
        // (or a later failed read) does not log the user out.
        let file_ok = self.save_file(cookie_header);
        match keyring_set(cookie_header) {
            Ok(()) => {
                if let Err(e) = &file_ok {
                    eprintln!("session file backup: {e}");
                }
                Ok(StoreKind::Keyring)
            }
            Err(e) => {
                eprintln!("keyring save: {e}; using encrypted file");
                file_ok?;
                Ok(StoreKind::EncryptedFile)
            }
        }
    }

    pub fn load(&self) -> Result<Option<(String, StoreKind)>> {
        let keyring = match keyring_get() {
            Ok(Some(s)) if !s.is_empty() => Some(s),
            _ => None,
        };
        let file = self.load_file()?;
        // Prefer a complete jar. A stale/incomplete keyring entry used to win
        // over a good encrypted file and leave the user signed out.
        match (keyring, file) {
            (Some(k), Some(f)) => {
                let k_ok = session_complete_from_header(&k);
                let f_ok = session_complete_from_header(&f);
                if f_ok && !k_ok {
                    Ok(Some((f, StoreKind::EncryptedFile)))
                } else if k_ok || session_ready_from_header(&k) {
                    Ok(Some((k, StoreKind::Keyring)))
                } else if f_ok || session_ready_from_header(&f) {
                    Ok(Some((f, StoreKind::EncryptedFile)))
                } else {
                    Ok(Some((k, StoreKind::Keyring)))
                }
            }
            (Some(k), None) => Ok(Some((k, StoreKind::Keyring))),
            (None, Some(f)) => Ok(Some((f, StoreKind::EncryptedFile))),
            (None, None) => Ok(None),
        }
    }

    pub fn clear(&self) -> Result<()> {
        let _ = keyring_delete();
        let _ = fs::remove_file(self.session_path());
        Ok(())
    }

    fn session_path(&self) -> PathBuf {
        self.data_dir.join("session.bin")
    }
    fn key_path(&self) -> PathBuf {
        self.data_dir.join("master.key")
    }

    fn load_or_create_key(&self) -> Result<[u8; 32]> {
        let p = self.key_path();
        if p.exists() {
            let mut buf = [0u8; 32];
            let mut f = fs::File::open(&p)?;
            f.read_exact(&mut buf)?;
            return Ok(buf);
        }
        let mut key = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut key);
        atomic_write_0600(&p, &key)?;
        Ok(key)
    }

    fn save_file(&self, plaintext: &str) -> Result<()> {
        let key = self.load_or_create_key()?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| anyhow!("encrypt: {e}"))?;
        let mut blob = Vec::with_capacity(12 + ct.len());
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(&ct);
        atomic_write_0600(&self.session_path(), &blob)
    }

    fn load_file(&self) -> Result<Option<String>> {
        let p = self.session_path();
        if !p.exists() {
            return Ok(None);
        }
        let blob = fs::read(&p)?;
        if blob.len() < 13 {
            return Ok(None);
        }
        let key = self.load_or_create_key()?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
        let nonce = Nonce::from_slice(&blob[..12]);
        let pt = cipher
            .decrypt(nonce, &blob[12..])
            .map_err(|_| anyhow!("session file could not be decrypted"))?;
        Ok(Some(String::from_utf8(pt)?))
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreKind {
    Keyring,
    EncryptedFile,
}


#[cfg_attr(not(unix), allow(unused_variables))]
fn restrict_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_mode(mode);
            let _ = fs::set_permissions(path, perms);
        }
    }
    let _ = mode;
}

fn atomic_write_0600(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    restrict_mode(&tmp, 0o600);
    fs::rename(&tmp, path)?;
    Ok(())
}

// macOS: the app is ad-hoc signed, so every update changes its code identity
// and Keychain re-prompts for the login password. Use the encrypted file
// store there instead (it is always written anyway).
#[cfg(target_os = "macos")]
fn keyring_set(_secret: &str) -> Result<()> {
    Err(anyhow!("keychain disabled on macOS"))
}
#[cfg(target_os = "macos")]
fn keyring_get() -> Result<Option<String>> {
    Ok(None)
}
#[cfg(target_os = "macos")]
fn keyring_delete() -> Result<()> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn keyring_set(secret: &str) -> Result<()> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).context("keyring")?;
    entry.set_password(secret).map_err(|e| anyhow!("{e}"))
}

#[cfg(not(target_os = "macos"))]
fn keyring_get() -> Result<Option<String>> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).context("keyring")?;
    match entry.get_password() {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow!("{e}")),
    }
}

#[cfg(not(target_os = "macos"))]
fn keyring_delete() -> Result<()> {
    let entry = keyring::Entry::new(SERVICE, ACCOUNT).context("keyring")?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow!("{e}")),
    }
}

/// Write a netscape cookie file with 0600 perms for yt-dlp.
pub fn write_netscape_file(path: &Path, cookies: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    atomic_write_0600(path, cookies.as_bytes())
}

pub fn remove_file_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_has_all_variants() {
        let h = "SAPISID=a; __Secure-1PAPISID=b; __Secure-3PAPISID=c";
        let out = authorization_for(h, "https://music.youtube.com", 1).unwrap();
        assert!(out.starts_with("SAPISIDHASH 1_"));
        assert!(out.contains(" SAPISID1PHASH 1_"));
        assert!(out.contains(" SAPISID3PHASH 1_"));
        let only = authorization_for("SAPISID=a", "https://music.youtube.com", 1).unwrap();
        assert!(!only.contains("1PHASH"));
        assert!(authorization_for("SID=x", "https://music.youtube.com", 1).is_none());
    }

    fn c(name: &str, value: &str, domain: &str) -> CookieRec {
        CookieRec {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
            path: "/".into(),
            secure: true,
            expires: Some(2000000000),
        }
    }

    #[test]
    fn locale_from_pref_parses() {
        let h = "SAPISID=x; PREF=tz=Europe.Bucharest&hl=ro&gl=RO; SID=y";
        assert_eq!(locale_from_pref(h), Some(("ro".into(), "RO".into())));
        assert_eq!(locale_from_pref("SAPISID=x"), None);
    }

    #[test]
    fn header_and_ready() {
        let cookies = vec![
            c("VISITOR_INFO1_LIVE", "abc", ".youtube.com"),
            c("SAPISID", "secret-sapi", ".youtube.com"),
            c("PREF", "f1=1", ".youtube.com"),
            c("unrelated", "x", ".example.com"),
        ];
        assert!(session_ready_from_cookies(&cookies));
        let h = to_header(&cookies);
        assert!(h.contains("SAPISID=secret-sapi"));
        assert!(h.contains("VISITOR_INFO1_LIVE=abc"));
        assert!(!h.contains("unrelated"));
        assert!(session_ready_from_header(&h));
        assert_eq!(cookie_names(&cookies), vec!["VISITOR_INFO1_LIVE", "SAPISID", "PREF", "unrelated"]);
    }

    #[test]
    fn header_prefers_youtube_sapisid_over_google() {
        let cookies = vec![
            c("SAPISID", "google-sapi", ".google.com"),
            c("SID", "google-sid", ".google.com"),
            c("SAPISID", "yt-sapi", ".youtube.com"),
            c("SID", "yt-sid", ".youtube.com"),
            c("LOGIN_INFO", "li", ".youtube.com"),
        ];
        let h = to_header(&cookies);
        assert!(h.contains("SAPISID=yt-sapi"), "got {h}");
        assert!(!h.contains("google-sapi"), "got {h}");
        assert!(h.contains("SID=yt-sid"), "got {h}");
        assert_eq!(sapisid_from_header(&h).as_deref(), Some("yt-sapi"));
        assert!(session_youtube_bound(&cookies));
        assert!(session_complete_from_cookies(&cookies));
    }

    #[test]
    fn google_only_cookies_are_not_youtube_bound() {
        let cookies = vec![
            c("SAPISID", "google-sapi", ".google.com"),
            c("SID", "google-sid", ".google.com"),
            c("__Secure-3PAPISID", "g3", ".google.com"),
            c("__Secure-3PSID", "gpsid", ".google.com"),
            c("LOGIN_INFO", "nope", ".google.com"),
        ];
        assert!(session_ready_from_cookies(&cookies));
        assert!(!session_youtube_bound(&cookies));
        assert!(!session_complete_from_cookies(&cookies));
    }

    #[test]
    fn not_ready_without_sapi() {
        let cookies = vec![c("YSC", "yy", ".youtube.com"), c("CONSENT", "YES", ".youtube.com")];
        assert!(!session_ready_from_cookies(&cookies));
        assert!(!session_ready_from_header(&to_header(&cookies)));
    }

    #[test]
    fn netscape_format() {
        let cookies = vec![c("SAPISID", "val", ".youtube.com")];
        let n = to_netscape(&cookies);
        assert!(n.contains("# Netscape"));
        assert!(n.contains(".youtube.com\tTRUE\t/\tTRUE\t2000000000\tSAPISID\tval"));
    }

    #[test]
    fn sapisidhash_known() {
        // SHA1("1000000000 s3cret https://music.youtube.com")
        let out = sapisidhash("s3cret", "https://music.youtube.com", 1_000_000_000);
        let expected = {
            let mut h = Sha1::new();
            h.update(b"1000000000 s3cret https://music.youtube.com");
            format!("SAPISIDHASH 1000000000_{}", hex::encode(h.finalize()))
        };
        assert_eq!(out, expected);
        assert!(out.starts_with("SAPISIDHASH 1000000000_"));
        assert_eq!(out.len(), "SAPISIDHASH 1000000000_".len() + 40);
    }

    #[test]
    fn file_store_roundtrip_and_clear() {
        let dir = std::env::temp_dir().join(format!("tarn-auth-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = SessionStore { data_dir: dir.clone() };
        let secret = "SAPISID=hello; __Secure-1PSID=world";
        store.save_file(secret).unwrap();
        let loaded = store.load_file().unwrap().unwrap();
        assert_eq!(loaded, secret);
        // file is not plaintext
        let raw = fs::read(store.session_path()).unwrap();
        let raw_s = String::from_utf8_lossy(&raw);
        assert!(!raw_s.contains("hello"));
        assert!(!raw_s.contains("SAPISID"));
        store.clear().unwrap();
        assert!(store.load_file().unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_redacts_value() {
        let cookie = c("SAPISID", "super-secret-value", ".youtube.com");
        let d = format!("{cookie:?}");
        assert!(d.contains("SAPISID"));
        assert!(!d.contains("super-secret-value"));
        assert!(d.contains("<redacted>"));
    }
}


/// Parse a Cookie request header into records (domain assumed `.youtube.com`).
pub fn cookies_from_header(header: &str) -> Vec<CookieRec> {
    let mut out = Vec::new();
    for part in header.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((n, v)) = part.split_once('=') else {
            continue;
        };
        if n.is_empty() {
            continue;
        }
        out.push(CookieRec {
            name: n.trim().to_string(),
            value: v.trim().to_string(),
            domain: ".youtube.com".into(),
            path: "/".into(),
            secure: true,
            expires: None,
        });
    }
    out
}

pub fn netscape_from_header(header: &str) -> String {
    to_netscape(&cookies_from_header(header))
}

static PENDING_SET_COOKIES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn note_set_cookies(lines: &[String]) {
    if let Ok(mut g) = PENDING_SET_COOKIES.lock() {
        g.extend(lines.iter().cloned());
    }
}

pub fn take_set_cookies() -> Vec<String> {
    PENDING_SET_COOKIES
        .lock()
        .map(|mut g| g.drain(..).collect())
        .unwrap_or_default()
}

/// Session health shared by InnerTube, the refresher and diagnostics.
/// Holds names and timestamps only, never cookie values.
pub mod health {
    use std::sync::Mutex;

    #[derive(Default, Clone)]
    pub struct Health {
        /// YouTube treated us as signed out since the last good refresh.
        pub stale: bool,
        pub stale_reason: String,
        pub stale_at: u64,
        pub last_refresh_at: u64,
        pub last_refresh_result: String,
        pub refreshes: u32,
        pub refresh_failures: u32,
        pub last_account_ok_at: u64,
        pub last_rotate: String,
    }

    static H: Mutex<Option<Health>> = Mutex::new(None);

    pub fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn with<R>(f: impl FnOnce(&mut Health) -> R) -> R {
        let mut g = H.lock().unwrap_or_else(|e| e.into_inner());
        f(g.get_or_insert_with(Health::default))
    }

    pub fn get() -> Health {
        with(|h| h.clone())
    }

    /// YouTube answered as signed out (401, empty account menu, ...).
    /// The refresher picks this up within ~30s.
    pub fn mark_stale(reason: &str) {
        let first = with(|h| {
            let first = !h.stale;
            if first {
                h.stale = true;
                h.stale_reason = reason.to_string();
                h.stale_at = now();
            }
            first
        });
        if first {
            crate::diag::log(format!("session health: stale ({reason}) - refresh queued"));
        }
    }

    pub fn account_ok() {
        let was = with(|h| {
            let was = h.stale;
            h.stale = false;
            h.last_account_ok_at = now();
            was
        });
        if was {
            crate::diag::log("session health: account answers again - recovered");
        }
    }

    pub fn refreshed(ok: bool, result: &str) {
        with(|h| {
            h.last_refresh_at = now();
            h.last_refresh_result = result.to_string();
            h.refreshes += 1;
            if !ok {
                h.refresh_failures += 1;
            }
        });
    }

    pub fn rotated(result: &str) {
        with(|h| h.last_rotate = result.to_string());
    }

    fn ago(t: u64) -> String {
        if t == 0 {
            "never".into()
        } else {
            format!("{}s ago", now().saturating_sub(t))
        }
    }

    pub fn summary() -> String {
        let h = get();
        format!(
            "session_stale={}{} last_account_ok={} last_refresh={} ({}) refreshes={} failures={} last_rotate={}",
            h.stale,
            if h.stale {
                format!(" ({}, {})", h.stale_reason, ago(h.stale_at))
            } else {
                String::new()
            },
            ago(h.last_account_ok_at),
            ago(h.last_refresh_at),
            if h.last_refresh_result.is_empty() { "-" } else { &h.last_refresh_result },
            h.refreshes,
            h.refresh_failures,
            if h.last_rotate.is_empty() { "-" } else { &h.last_rotate },
        )
    }
}

/// Names of cookies whose value differs between two headers (added,
/// removed or changed). Values are never returned.
pub fn changed_cookie_names(old: &str, new: &str) -> Vec<String> {
    let map = |h: &str| -> std::collections::BTreeMap<String, String> {
        h.split(';')
            .filter_map(|p| p.trim().split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect()
    };
    let (a, b) = (map(old), map(new));
    let mut out: Vec<String> = Vec::new();
    for (k, v) in &b {
        match a.get(k) {
            Some(o) if o == v => {}
            Some(_) => out.push(k.clone()),
            None => out.push(format!("+{k}")),
        }
    }
    for k in a.keys() {
        if !b.contains_key(k) {
            out.push(format!("-{k}"));
        }
    }
    out
}

/// True when the jar carries Google's device-bound session cookies.
pub fn is_device_bound(header: &str) -> bool {
    header_value(header, "__Secure-1PSIDRTS").is_some()
        || header_value(header, "__Secure-3PSIDRTS").is_some()
}
