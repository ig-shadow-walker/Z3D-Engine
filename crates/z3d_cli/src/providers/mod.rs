//! Other AI 3D services a person can use instead of Zetta 3D, with their own API key: Meshy
//! (meshy.ai) and Tripo (tripo3d.ai). Zetta 3D is z3d's own connection and comes first (it signs in
//! with the person's Zetta account and needs no key); these are there so no one is locked in.
//!
//! Each provider is connected with the person's own API key (`z3d connect meshy`, `z3d connect
//! tripo`, or MESHY_API_KEY / TRIPO_API_KEY), kept in the system keychain (macOS, Windows) or in a
//! 0600 file under `~/.z3d/<provider>/`. Their commands (`z3d meshy …`, `z3d tripo …`) follow the
//! Zetta commands' contract: JSON on stdout, errors as `{"error":{…}}` on stderr, the same exit
//! codes, and nothing spent without `--yes` or `--max-credits` after a price.

pub mod meshy;
pub mod tripo;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::zetta::{Out, ZResult, ZettaError, exit};

/// A service connected with the person's own API key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Meshy,
    Tripo,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Meshy, Provider::Tripo];

    pub fn id(self) -> &'static str {
        match self {
            Provider::Meshy => "meshy",
            Provider::Tripo => "tripo",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Meshy => "Meshy",
            Provider::Tripo => "Tripo",
        }
    }

    /// The environment variable that wins over a saved key (never written down).
    pub fn env_var(self) -> &'static str {
        match self {
            Provider::Meshy => "MESHY_API_KEY",
            Provider::Tripo => "TRIPO_API_KEY",
        }
    }

    /// Where the person makes a key.
    pub fn key_page(self) -> &'static str {
        match self {
            Provider::Meshy => "https://www.meshy.ai/settings/api",
            Provider::Tripo => "https://developers.tripo3d.ai/en/keys",
        }
    }

    /// The API's base address (overridable for tests and proxies).
    pub fn api_base(self) -> String {
        let (var, default) = match self {
            Provider::Meshy => ("Z3D_MESHY_API_URL", "https://api.meshy.ai"),
            Provider::Tripo => ("Z3D_TRIPO_API_URL", "https://openapi.tripo3d.ai/v3"),
        };
        std::env::var(var).unwrap_or_else(|_| default.to_string()).trim_end_matches('/').to_string()
    }

    fn keychain_service(self) -> String {
        format!("z3d-{}", self.id())
    }
}

/// A saved key.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedKey {
    pub key: String,
    pub saved_at: String,
}

/// Where a key came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    Env,
    Keychain,
    File,
}

impl KeySource {
    pub fn label(self, provider: Provider) -> String {
        match self {
            KeySource::Env => provider.env_var().to_string(),
            KeySource::Keychain => "the system keychain".into(),
            KeySource::File => format!("~/.z3d/{}/credentials.json", provider.id()),
        }
    }
}

/// A key as people may see it: the start and the last four characters.
pub fn key_hint(key: &str) -> String {
    if key.len() <= 12 {
        return "…".into();
    }
    format!("{}…{}", &key[..6], &key[key.len() - 4..])
}

fn keychain_off() -> bool {
    std::env::var("Z3D_ZETTA_NO_KEYCHAIN").is_ok_and(|v| v == "1") || cfg!(test)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod keychain {
    pub fn get(service: &str) -> Option<String> {
        keyring::Entry::new(service, "default").ok()?.get_password().ok()
    }
    pub fn set(service: &str, value: &str) -> bool {
        keyring::Entry::new(service, "default").and_then(|e| e.set_password(value)).is_ok()
    }
    pub fn delete(service: &str) -> bool {
        keyring::Entry::new(service, "default").and_then(|e| e.delete_credential()).is_ok()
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

fn file_path(provider: Provider) -> ZResult<PathBuf> {
    let home = crate::download::z3d_home().map_err(|e| ZettaError::new("IO_ERROR", e))?;
    Ok(home.join(provider.id()).join("credentials.json"))
}

fn read_file(provider: Provider) -> BTreeMap<String, SavedKey> {
    file_path(provider).ok().and_then(|p| fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_file(provider: Provider, all: &BTreeMap<String, SavedKey>) -> ZResult<()> {
    let path = file_path(provider)?;
    if all.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, serde_json::to_string_pretty(all).unwrap_or_default())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&temp, &path)?;
    Ok(())
}

/// The key for a provider: its environment variable, then the keychain, then the file.
pub fn get_key(provider: Provider) -> Option<(String, KeySource)> {
    if let Ok(key) = std::env::var(provider.env_var()) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Some((key, KeySource::Env));
        }
    }
    if !keychain_off()
        && let Some(text) = keychain::get(&provider.keychain_service())
        && let Ok(saved) = serde_json::from_str::<SavedKey>(&text)
    {
        return Some((saved.key, KeySource::Keychain));
    }
    read_file(provider).remove("default").map(|s| (s.key, KeySource::File))
}

/// The key, or a clear error saying how to connect (and that Zetta 3D needs no key).
pub fn require_key(provider: Provider) -> ZResult<String> {
    get_key(provider).map(|(k, _)| k).ok_or_else(|| {
        ZettaError::new("NOT_CONNECTED", format!("{} isn't connected: it needs the person's own {} API key.", provider.name(), provider.name())).hint(format!(
            "Ask the person to run `z3d connect {}` with a key from {} (or set {}). Zetta 3D, z3d's own service, needs no key: `z3d connect zetta`.",
            provider.id(),
            provider.key_page(),
            provider.env_var()
        ))
    })
}

fn save_key(provider: Provider, key: &str) -> ZResult<KeySource> {
    let saved = SavedKey { key: key.to_string(), saved_at: crate::zetta::credentials::now_rfc3339() };
    let text = serde_json::to_string(&saved).unwrap_or_default();
    if !keychain_off() && keychain::set(&provider.keychain_service(), &text) {
        let mut all = read_file(provider);
        if all.remove("default").is_some() {
            write_file(provider, &all)?;
        }
        return Ok(KeySource::Keychain);
    }
    let mut all = read_file(provider);
    all.insert("default".into(), saved);
    write_file(provider, &all)?;
    Ok(KeySource::File)
}

fn forget_key(provider: Provider) -> ZResult<bool> {
    let from_keychain = !keychain_off() && keychain::delete(&provider.keychain_service());
    let mut all = read_file(provider);
    let from_file = all.remove("default").is_some();
    if from_file {
        write_file(provider, &all)?;
    }
    Ok(from_keychain || from_file)
}

fn read_key_input(provider: Provider) -> ZResult<String> {
    let stdin = io::stdin();
    let key = if stdin.is_terminal() {
        eprint!("Paste your {} API key (from {}; it isn't shown): ", provider.name(), provider.key_page());
        let _ = io::stderr().flush();
        read_hidden()?
    } else {
        let mut text = String::new();
        stdin.lock().read_to_string(&mut text)?;
        text
    };
    let key = key.trim().to_string();
    if key.len() < 16 || key.contains(char::is_whitespace) {
        return Err(ZettaError::new("INVALID_API_KEY", format!("That doesn't look like a {} API key.", provider.name())).hint(format!("Copy it from {} and pipe it in: `echo $KEY | z3d connect {}`.", provider.key_page(), provider.id())));
    }
    Ok(key)
}

fn read_hidden() -> ZResult<String> {
    #[cfg(unix)]
    {
        let off = std::process::Command::new("stty").arg("-echo").stdin(std::process::Stdio::inherit()).status().is_ok_and(|s| s.success());
        let mut line = String::new();
        let read = io::BufRead::read_line(&mut io::stdin().lock(), &mut line);
        if off {
            let _ = std::process::Command::new("stty").arg("echo").stdin(std::process::Stdio::inherit()).status();
            eprintln!();
        }
        read?;
        Ok(line)
    }
    #[cfg(not(unix))]
    {
        let mut line = String::new();
        io::BufRead::read_line(&mut io::stdin().lock(), &mut line)?;
        Ok(line)
    }
}

/// Checks a key with a free request (the account's balance) and returns what it says.
fn check(provider: Provider, key: &str) -> ZResult<Value> {
    match provider {
        Provider::Meshy => meshy::balance(&meshy::Api::new(key)),
        Provider::Tripo => tripo::balance(&tripo::Api::new(key)),
    }
}

/// `z3d connect meshy|tripo`: the person's own key, checked, then saved.
pub fn connect(provider: Provider, out: Out) -> ZResult<u8> {
    if std::env::var(provider.env_var()).is_ok_and(|v| !v.trim().is_empty()) {
        out.note(&format!("Note: {} is set, so z3d uses it whatever is saved here.", provider.env_var()));
    }
    out.note(&format!("{} works with your own {} account and API key; its credits are billed by {}. (Zetta 3D is z3d's own service and needs no key: `z3d connect zetta`.)", provider.name(), provider.name(), provider.name()));
    let key = read_key_input(provider)?;
    let balance = check(provider, &key)?;
    let source = save_key(provider, &key)?;
    let value = json!({ "connected": true, "service": provider.id(), "key": key_hint(&key), "savedIn": source.label(provider), "balance": balance });
    out.result(&value, || format!("Connected to {} with key {} (saved in {}). Agents can now use `z3d {} …`; each paid step shows its price first.", provider.name(), key_hint(&key), source.label(provider), provider.id()));
    Ok(exit::OK)
}

/// `z3d disconnect meshy|tripo`.
pub fn disconnect(provider: Provider, out: Out) -> ZResult<u8> {
    let had = forget_key(provider)?;
    let env_still = std::env::var(provider.env_var()).is_ok_and(|v| !v.trim().is_empty());
    let value = json!({ "connected": false, "service": provider.id(), "forgot": had, "envStillSet": env_still });
    out.result(&value, || {
        let mut text = if had { format!("Disconnected from {}: its key is gone from this computer.", provider.name()) } else { format!("{} wasn't connected on this computer.", provider.name()) };
        if env_still {
            text.push_str(&format!(" {} is still set, so z3d keeps using that key until it's unset.", provider.env_var()));
        }
        text
    });
    Ok(exit::OK)
}

/// A provider's state for `z3d connections`.
pub fn status_value(provider: Provider, check_it: bool) -> Value {
    let Some((key, source)) = get_key(provider) else {
        return json!({ "service": provider.id(), "name": provider.name(), "connected": false, "how": format!("z3d connect {} (your own {} API key)", provider.id(), provider.name()) });
    };
    let mut value = json!({ "service": provider.id(), "name": provider.name(), "connected": true, "key": key_hint(&key), "from": source.label(provider) });
    if check_it {
        match check(provider, &key) {
            Ok(balance) => {
                value["working"] = json!(true);
                value["balance"] = balance;
            }
            Err(e) => {
                value["working"] = json!(false);
                value["problem"] = e.to_json()["error"].clone();
            }
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_hinted_and_named() {
        assert_eq!(key_hint("msy_abcdefghijklmnop1234"), "msy_ab…1234");
        assert_eq!(Provider::Tripo.env_var(), "TRIPO_API_KEY");
        assert!(Provider::Meshy.api_base().starts_with("http"));
        let missing = require_key(Provider::Meshy);
        if std::env::var("MESHY_API_KEY").is_err() && read_file(Provider::Meshy).is_empty() {
            let e = missing.unwrap_err();
            assert_eq!(e.code, "NOT_CONNECTED");
            assert!(e.hint.unwrap().contains("z3d connect zetta"));
        }
    }
}
