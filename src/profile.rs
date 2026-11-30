//! Optional separate profile, chosen with the SHOTBOAT_PROFILE environment variable.
//!
//! With `SHOTBOAT_PROFILE=test`, everything that identifies the app gets a `-test` suffix:
//! settings and library folders, the log folder, window classes, and the single-instance lock.
//! Global hotkeys are not registered (they belong to the real copy). So a test copy can run next
//! to the copy you use every day without touching its settings, library or hotkeys.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;

pub fn suffix() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let p: String = std::env::var("SHOTBOAT_PROFILE")
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(20)
            .collect();
        if p.is_empty() { String::new() } else { format!("-{p}") }
    })
}

pub fn is_default() -> bool {
    suffix().is_empty()
}

/// `base` plus the profile suffix ("Shotboat" → "Shotboat-test").
pub fn name(base: &str) -> String {
    format!("{base}{}", suffix())
}

/// The same as a wide string for Win32 (cached for the life of the process).
pub fn pw(base: &str) -> PCWSTR {
    static CACHE: OnceLock<Mutex<HashMap<String, &'static [u16]>>> = OnceLock::new();
    let mut m = CACHE.get_or_init(Default::default).lock().unwrap();
    let w = m.entry(base.to_string()).or_insert_with(|| {
        let v: Vec<u16> = name(base).encode_utf16().chain(std::iter::once(0)).collect();
        Box::leak(v.into_boxed_slice())
    });
    PCWSTR(w.as_ptr())
}
