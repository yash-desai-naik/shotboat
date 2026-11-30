//! Update check against GitHub Releases.
//!
//! The only time Shotboat goes online. With "Check for updates" on (Settings), it asks GitHub for
//! the latest release about half a minute after starting and then once a day. Nothing about you or
//! your screenshots is sent: it is a plain request for the public release list.
//!
//! When a newer version exists, the tray offers it (a Windows notification and a menu item). For an
//! installed copy, accepting downloads the installer, checks it against the release's
//! SHA256SUMS.txt, and hands over to a copy of this exe (`--apply-update`) that waits for Shotboat
//! to quit, runs the installer silently into the same folder and starts the new version. A portable
//! or self-built copy opens the release page instead.

use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::Networking::WinHttp::*;
use windows::core::PCWSTR;

pub const REPO: &str = "yash-desai-naik/shotboat";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub setup_name: String,
    pub setup_url: Option<String>,
    pub sums_url: Option<String>,
}

static AVAILABLE: Mutex<Option<Release>> = Mutex::new(None);
static NOTIFIED: Mutex<Option<String>> = Mutex::new(None);
static BUSY: Mutex<bool> = Mutex::new(false);

/// A newer release found by the last check, if any.
pub fn available() -> Option<Release> {
    AVAILABLE.lock().unwrap().clone()
}

/// The running version. A test profile may pretend to be older (SHOTBOAT_PRETEND_VERSION).
pub fn current_version() -> String {
    if !crate::profile::is_default() {
        if let Ok(v) = std::env::var("SHOTBOAT_PRETEND_VERSION") {
            if parse_version(&v).is_some() {
                return v;
            }
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches('v');
    let s = s.split(['-', '+']).next()?;
    let mut it = s.split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    if it.next().is_some() { None } else { Some(v) }
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Installed by the installer (its uninstaller sits next to the exe)?
pub fn is_installed() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("unins000.exe").exists()))
        .unwrap_or(false)
}

fn work_dir() -> PathBuf {
    std::env::temp_dir().join(crate::profile::name("Shotboat")).join("update")
}

// ---------------------------------------------------------------- HTTP (WinHTTP, built into Windows)

struct H(*mut core::ffi::c_void);
impl Drop for H {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// GET an https URL (redirects followed). Returns the body; errors on a non-200 status.
pub fn http_get(url: &str, accept: &str) -> Result<Vec<u8>> {
    let rest = url.strip_prefix("https://").ok_or_else(|| anyhow!("not an https URL"))?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    unsafe {
        // A generic client name: nothing that identifies the user.
        let agent = w(&format!("Shotboat-updater/{}", env!("CARGO_PKG_VERSION")));
        let s = H(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if s.0.is_null() {
            bail!("WinHttpOpen failed");
        }
        let _ = WinHttpSetTimeouts(s.0, 15_000, 15_000, 30_000, 60_000);
        let hw = w(host);
        let c = H(WinHttpConnect(s.0, PCWSTR(hw.as_ptr()), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if c.0.is_null() {
            bail!("couldn't connect to {host}");
        }
        let pw = w(path);
        let verb = w("GET");
        let r = H(WinHttpOpenRequest(c.0, PCWSTR(verb.as_ptr()), PCWSTR(pw.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if r.0.is_null() {
            bail!("WinHttpOpenRequest failed");
        }
        let headers: Vec<u16> = format!("Accept: {accept}\r\n").encode_utf16().collect();
        WinHttpSendRequest(r.0, Some(&headers), None, 0, 0, 0).context("couldn't reach GitHub")?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).context("no answer from GitHub")?;
        let mut status: u32 = 0;
        let mut len = 4u32;
        WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            std::ptr::null_mut(),
        )?;
        if status != 200 {
            bail!("GitHub answered {status}");
        }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got)?;
            if got == 0 {
                break;
            }
            body.extend_from_slice(&buf[..got as usize]);
            if body.len() > 200 * 1024 * 1024 {
                bail!("download too large");
            }
        }
        Ok(body)
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let mut out = [0u8; 32];
    unsafe {
        let _ = BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out);
    }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------- checking

/// Ask GitHub for the latest release. `Ok(None)` when this copy is up to date.
pub fn check() -> Result<Option<Release>> {
    let body = http_get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), "application/vnd.github+json")?;
    let v: serde_json::Value = serde_json::from_slice(&body).context("unexpected answer from GitHub")?;
    let tag = v["tag_name"].as_str().ok_or_else(|| anyhow!("no tag in the latest release"))?;
    let version = tag.trim_start_matches('v').to_string();
    if !is_newer(&version, &current_version()) {
        return Ok(None);
    }
    let setup_name = format!("Shotboat_{version}_x64-setup.exe");
    let asset = |name: &str| {
        v["assets"].as_array().and_then(|a| {
            a.iter()
                .find(|x| x["name"].as_str() == Some(name))
                .and_then(|x| x["browser_download_url"].as_str())
                .map(str::to_string)
        })
    };
    Ok(Some(Release {
        page: v["html_url"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://github.com/{REPO}/releases/latest")),
        setup_url: asset(&setup_name),
        sums_url: asset("SHA256SUMS.txt"),
        setup_name,
        version,
    }))
}

/// Check now on a worker thread. `manual`: say so when there's nothing new or the check failed.
pub fn check_in_background(manual: bool) {
    std::thread::spawn(move || run_check(manual));
}

fn run_check(manual: bool) {
    match check() {
        Ok(Some(r)) => {
            crate::log(&format!("update: {} available", r.version));
            *AVAILABLE.lock().unwrap() = Some(r.clone());
            let first = NOTIFIED.lock().unwrap().as_deref() != Some(r.version.as_str());
            if first || manual {
                *NOTIFIED.lock().unwrap() = Some(r.version.clone());
                let body = if is_installed() {
                    "Click to update. Shotboat restarts by itself in a few seconds."
                } else {
                    "Click to open the download page."
                };
                crate::shell::notify(&format!("Shotboat {} is available", r.version), body);
            }
        }
        Ok(None) => {
            crate::log("update: up to date");
            *AVAILABLE.lock().unwrap() = None;
            if manual {
                crate::shell::toast(format!("Shotboat {} is up to date", current_version()));
            }
        }
        Err(e) => {
            crate::log(&format!("update check failed: {e:#}"));
            if manual {
                crate::shell::toast(format!("Couldn't check for updates: {e}"));
            }
        }
    }
}

/// Background schedule: about 30 s after start, then once a day, while the setting is on.
pub fn start_schedule() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        loop {
            if crate::settings::get().check_updates {
                run_check(false);
            }
            std::thread::sleep(Duration::from_secs(24 * 60 * 60));
        }
    });
}

// ---------------------------------------------------------------- installing

/// The user accepted the update (notification click or tray item).
pub fn accept() {
    let Some(r) = available() else {
        check_in_background(true);
        return;
    };
    if !is_installed() || r.setup_url.is_none() || r.sums_url.is_none() {
        crate::shell::open_path(&r.page);
        return;
    }
    {
        let mut b = BUSY.lock().unwrap();
        if *b {
            return;
        }
        *b = true;
    }
    std::thread::spawn(move || {
        crate::shell::toast(format!("Downloading Shotboat {}…", r.version));
        match prepare_and_launch(&r) {
            Ok(()) => {
                crate::log(&format!("update: handing over to the installer for {}", r.version));
                crate::shell::quit_self();
            }
            Err(e) => {
                crate::log(&format!("update failed: {e:#}"));
                // Clicking this notification (or the tray item) now opens the download page.
                if let Some(a) = AVAILABLE.lock().unwrap().as_mut() {
                    a.setup_url = None;
                }
                crate::shell::notify("Shotboat couldn't update", &format!("{e}. Click to open the download page."));
                *BUSY.lock().unwrap() = false;
            }
        }
    });
}

fn prepare_and_launch(r: &Release) -> Result<()> {
    let dir = work_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let setup = http_get(r.setup_url.as_deref().unwrap(), "application/octet-stream").context("download failed")?;
    let sums = http_get(r.sums_url.as_deref().unwrap(), "application/octet-stream").context("download failed")?;
    let sums = String::from_utf8_lossy(&sums);
    let expected = sums
        .lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            Some((p.next()?, p.next()?.trim_start_matches('*')))
        })
        .find(|(_, f)| *f == r.setup_name)
        .map(|(h, _)| h.to_ascii_lowercase())
        .ok_or_else(|| anyhow!("the release has no checksum for the installer"))?;
    let actual = sha256_hex(&setup);
    if actual != expected {
        bail!("the download doesn't match its checksum");
    }
    let setup_path = dir.join(&r.setup_name);
    std::fs::write(&setup_path, &setup)?;

    // The installer replaces this exe, so the hand-over runs from a copy of it.
    let me = std::env::current_exe()?;
    let install_dir = me.parent().ok_or_else(|| anyhow!("no install folder"))?.to_path_buf();
    let helper = dir.join("shotboat-updater.exe");
    std::fs::copy(&me, &helper)?;
    std::process::Command::new(&helper)
        .arg("--apply-update")
        .arg(&setup_path)
        .arg(std::process::id().to_string())
        .arg(&install_dir)
        .spawn()
        .context("couldn't start the updater")?;
    Ok(())
}

/// `shotboat --apply-update <setup.exe> <pid> <install dir>`: wait for Shotboat to quit, run the
/// installer silently into the same folder, then start Shotboat again (the new one, or the old one
/// if installing failed).
pub fn apply_update(setup: &Path, pid: u32, install_dir: &Path) -> i32 {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 30_000);
            let _ = CloseHandle(h);
        }
    }
    let log = setup.with_extension("log");
    let status = std::process::Command::new(setup)
        .arg("/VERYSILENT")
        .arg("/SUPPRESSMSGBOXES")
        .arg("/NORESTART")
        .arg(format!("/DIR={}", install_dir.display()))
        .arg(format!("/LOG={}", log.display()))
        .status();
    let ok = matches!(&status, Ok(s) if s.success());
    crate::log(&format!("apply-update: installer {}", if ok { "finished" } else { "failed" }));
    let exe = install_dir.join("shotboat.exe");
    let _ = std::process::Command::new(&exe).spawn();
    if ok { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.1.4"), Some((0, 1, 4)));
        assert_eq!(parse_version("1.2.3-beta"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.4", "0.1.4"));
        assert!(!is_newer("0.1.3", "0.1.4"));
        assert!(!is_newer("junk", "0.1.4"));
    }

    #[test]
    fn sha256() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
