//! The Svelte app's gettext-style strings (`src/lib/i18n.svelte.ts`): English
//! text is the key, `ro.json` the Romanian dictionary.

use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::RwLock;

static RO: OnceLock<HashMap<String, String>> = OnceLock::new();
static LOCALE: RwLock<Locale> = RwLock::new(Locale::En);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Locale {
    En,
    Ro,
}

fn ro() -> &'static HashMap<String, String> {
    RO.get_or_init(|| serde_json::from_str(include_str!("../../../../src/lib/i18n/ro.json")).unwrap_or_default())
}

/// OS language if we have it, else English (`systemLocale`).
pub fn system_locale() -> Locale {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(v) = std::env::var(var) {
            let base = v.to_lowercase();
            if base.starts_with("ro") {
                return Locale::Ro;
            }
            if !base.is_empty() && base != "c" && base != "posix" {
                return Locale::En;
            }
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Some(l) = sys_locale() {
        if l.to_lowercase().starts_with("ro") {
            return Locale::Ro;
        }
    }
    Locale::En
}

#[cfg(any(target_os = "macos", windows))]
fn sys_locale() -> Option<String> {
    None
}

pub fn resolve(pref: &str) -> Locale {
    match pref {
        "en" => Locale::En,
        "ro" => Locale::Ro,
        _ => system_locale(),
    }
}

pub fn set_locale(l: Locale) {
    *LOCALE.write() = l;
    tarn_lib::dj::speak_ro(l == Locale::Ro);
}

pub fn locale() -> Locale {
    *LOCALE.read()
}

/// `t(key)`.
pub fn tr(key: &str) -> String {
    if locale() == Locale::Ro {
        if let Some(v) = ro().get(key) {
            return v.clone();
        }
    }
    key.to_string()
}

/// `t(key, { name: value })`: replaces `{name}`.
pub fn trf(key: &str, vars: &[(&str, &str)]) -> String {
    let mut s = tr(key);
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}
