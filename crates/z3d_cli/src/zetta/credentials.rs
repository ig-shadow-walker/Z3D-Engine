//! Where z3d keeps the Zetta 3D sign-in, and which server it talks to.
//!
//! One saved sign-in per profile: a session from the browser connect page (30 days) or an API key
//! (`zk_live_…`, until revoked). It lives in the system keychain where there is one (macOS
//! Keychain, Windows Credential Manager), otherwise in `~/.z3d/zetta/credentials.json` with mode
//! 0600. `ZETTA_API_KEY` wins over anything saved and is never written down.
//!
//! Profiles: `default` (zetta3d.ai) and `local` (a development server on this machine) are built
//! in; `Z3D_ZETTA_API_URL` and `Z3D_ZETTA_SITE_URL` point the `default` profile elsewhere.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{ZResult, ZettaError};

pub const DEFAULT_API_URL: &str = "https://api.zetta3d.ai/api";
pub const DEFAULT_SITE_URL: &str = "https://zetta3d.ai";
const KEYCHAIN_SERVICE: &str = "z3d-zetta3d";
pub const API_KEY_VAR: &str = "ZETTA_API_KEY";

/// A server to talk to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// The API's base, ending in /api.
    pub api_url: String,
    /// The website (its connect page signs z3d in).
    pub site_url: String,
}

impl Profile {
    /// The profile named (or chosen by `Z3D_ZETTA_PROFILE`, else `default`).
    pub fn pick(name: Option<&str>) -> ZResult<Profile> {
        let chosen = name.map(str::to_string).or_else(|| std::env::var("Z3D_ZETTA_PROFILE").ok()).unwrap_or_else(|| "default".into());
        match chosen.as_str() {
            "default" => Ok(Profile {
                name: chosen.clone(),
                api_url: std::env::var("Z3D_ZETTA_API_URL").unwrap_or_else(|_| DEFAULT_API_URL.into()).trim_end_matches('/').to_string(),
                site_url: std::env::var("Z3D_ZETTA_SITE_URL").unwrap_or_else(|_| DEFAULT_SITE_URL.into()).trim_end_matches('/').to_string(),
            }),
            "local" => Ok(Profile { name: chosen.clone(), api_url: "http://localhost:4000/api".into(), site_url: "http://localhost:3000".into() }),
            other => Err(ZettaError::usage(format!("There's no Zetta profile called {other}: use `default` (zetta3d.ai) or `local` (a server on this machine), or point `default` elsewhere with Z3D_ZETTA_API_URL and Z3D_ZETTA_SITE_URL."))),
        }
    }
}

/// What kind of credential a token is: every API key starts `zk_`; a session never does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Session,
    ApiKey,
}

pub fn kind_of(token: &str) -> Kind {
    if token.starts_with("zk_") { Kind::ApiKey } else { Kind::Session }
}

/// A saved sign-in.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Credential {
    pub token: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Sessions only: when it stops working (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub saved_at: String,
}

/// Where a credential came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Env,
    Keychain,
    File,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Env => "ZETTA_API_KEY",
            Source::Keychain => "the system keychain",
            Source::File => "~/.z3d/zetta/credentials.json",
        }
    }
}

/// An API key as people may see it: `zk_live_Ab3x…wxyz`.
pub fn key_hint(token: &str) -> String {
    if token.len() <= 16 {
        return "zk_…".into();
    }
    format!("{}…{}", &token[..12], &token[token.len() - 4..])
}

fn file_path() -> ZResult<PathBuf> {
    let home = crate::download::z3d_home().map_err(|e| ZettaError::new("IO_ERROR", e))?;
    Ok(home.join("zetta").join("credentials.json"))
}

fn keychain_off() -> bool {
    std::env::var("Z3D_ZETTA_NO_KEYCHAIN").is_ok_and(|v| v == "1") || cfg!(test)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod keychain {
    pub fn get(profile: &str) -> Option<String> {
        keyring::Entry::new(super::KEYCHAIN_SERVICE, profile).ok()?.get_password().ok()
    }
    pub fn set(profile: &str, value: &str) -> bool {
        keyring::Entry::new(super::KEYCHAIN_SERVICE, profile).and_then(|e| e.set_password(value)).is_ok()
    }
    pub fn delete(profile: &str) -> bool {
        keyring::Entry::new(super::KEYCHAIN_SERVICE, profile).and_then(|e| e.delete_credential()).is_ok()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod keychain {
    pub fn get(_: &str) -> Option<String> {
        None
    }
    pub fn set(_: &str, _: &str) -> bool {
        false
    }
    pub fn delete(_: &str) -> bool {
        false
    }
}

fn read_file() -> BTreeMap<String, Credential> {
    file_path().ok().and_then(|p| fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_file(all: &BTreeMap<String, Credential>) -> ZResult<()> {
    let path = file_path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    if all.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    let text = serde_json::to_string_pretty(all).unwrap_or_default();
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&temp, &path)?;
    Ok(())
}

/// The sign-in for a profile: `ZETTA_API_KEY`, then the keychain, then the file.
pub fn get(profile: &str, ignore_env: bool) -> ZResult<Option<(Credential, Source)>> {
    if !ignore_env && let Ok(key) = std::env::var(API_KEY_VAR) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            if kind_of(&key) != Kind::ApiKey {
                return Err(ZettaError::new("INVALID_API_KEY", "ZETTA_API_KEY isn't an API key (they start with zk_live_).").hint("Make one on zetta3d.ai under Profile › API keys, or unset ZETTA_API_KEY and run `z3d connect zetta`."));
            }
            return Ok(Some((Credential { token: key, kind: Kind::ApiKey, email: None, plan: None, expires_at: None, saved_at: String::new() }, Source::Env)));
        }
    }
    if !keychain_off()
        && let Some(text) = keychain::get(profile)
        && let Ok(credential) = serde_json::from_str::<Credential>(&text)
    {
        return Ok(Some((credential, Source::Keychain)));
    }
    Ok(read_file().remove(profile).map(|c| (c, Source::File)))
}

/// Saves a profile's sign-in (replacing what was there); returns where it went.
pub fn save(profile: &str, credential: &Credential) -> ZResult<Source> {
    let text = serde_json::to_string(credential).unwrap_or_default();
    if !keychain_off() && keychain::set(profile, &text) {
        // One place only: a copy left in the file would outlive a sign-out from the keychain.
        let mut all = read_file();
        if all.remove(profile).is_some() {
            write_file(&all)?;
        }
        return Ok(Source::Keychain);
    }
    let mut all = read_file();
    all.insert(profile.to_string(), credential.clone());
    write_file(&all)?;
    Ok(Source::File)
}

/// Forgets a profile's saved sign-in; true when there was one.
pub fn forget(profile: &str) -> ZResult<bool> {
    let from_keychain = !keychain_off() && keychain::delete(profile);
    let mut all = read_file();
    let from_file = all.remove(profile).is_some();
    if from_file {
        write_file(&all)?;
    }
    Ok(from_keychain || from_file)
}

/// Now, as RFC 3339 (UTC), without a date crate.
pub fn now_rfc3339() -> String {
    rfc3339(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
}

/// Seconds since 1970 as RFC 3339 (UTC).
pub fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil from days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Seconds since 1970 from RFC 3339 (the forms the API sends: `2026-11-28T10:00:00.000Z`).
pub fn parse_rfc3339(text: &str) -> Option<u64> {
    let t = text.trim();
    let (date, time) = t.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let time = time.trim_end_matches('Z');
    let time = time.split(['+']).next()?;
    let mut parts = time.split(':');
    let (h, min) = (parts.next()?.parse::<i64>().ok()?, parts.next()?.parse::<i64>().ok()?);
    let s: f64 = parts.next().unwrap_or("0").parse().ok()?;
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + min * 60 + s as i64).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        for secs in [0u64, 951_782_400, 1_795_821_488, 4_102_444_800] {
            assert_eq!(parse_rfc3339(&rfc3339(secs)), Some(secs), "{}", rfc3339(secs));
        }
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(parse_rfc3339("2026-11-28T10:00:00.000Z"), parse_rfc3339("2026-11-28T10:00:00Z"));
    }

    #[test]
    fn keys_and_sessions_are_told_apart() {
        assert_eq!(kind_of("zk_live_abc"), Kind::ApiKey);
        assert_eq!(kind_of("eyJhbGc"), Kind::Session);
        assert_eq!(key_hint("zk_live_Ab3xQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQwxyz"), "zk_live_Ab3x…wxyz");
    }

    #[test]
    fn profiles() {
        assert_eq!(Profile::pick(Some("local")).unwrap().api_url, "http://localhost:4000/api");
        assert!(Profile::pick(Some("nope")).is_err());
    }
}
