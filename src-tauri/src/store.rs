//! Local settings: identity key, access password and saved devices.

use std::path::PathBuf;

use anyhow::Result;
use rand::Rng;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub id: String,
    /// Nine-digit short ID, "123 456 789" (derived from `id`).
    #[serde(default)]
    pub code: String,
    /// Kept so a saved device connects with one tap (unattended access).
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    secret_key: String,
    /// The automatic password, shown on screen.
    pub password: String,
    /// The fixed password, valid alongside the automatic one. Only its derived
    /// key is kept (hex), so it never shows on screen or in this file.
    #[serde(default)]
    pub fixed_key: String,
    #[serde(default = "yes")]
    pub allow_access: bool,
    /// Others may ask to connect without the password; someone must accept.
    #[serde(default = "yes")]
    pub allow_requests: bool,
    #[serde(default)]
    pub devices: Vec<Device>,
}

fn yes() -> bool {
    true
}

pub struct Store {
    path: PathBuf,
    pub config: Config,
}

impl Store {
    pub fn load(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("config.json");
        let config = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(_) => Config {
                secret_key: hex(&iroh::SecretKey::generate().to_bytes()),
                password: random_password(),
                fixed_key: String::new(),
                allow_access: true,
                allow_requests: true,
                devices: Vec::new(),
            },
        };
        let store = Store { path, config };
        store.save()?;
        Ok(store)
    }

    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.config)?)?;
        restrict(&tmp);
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn secret_key(&self) -> iroh::SecretKey {
        let mut bytes = [0u8; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&self.config.secret_key[i * 2..i * 2 + 2], 16).unwrap_or(0);
        }
        iroh::SecretKey::from_bytes(&bytes)
    }
}

/// Eight characters without look-alikes (0/O, 1/l/I).
pub fn random_password() -> String {
    // No look-alikes (0/O, 1/l/I); 10 of 55 symbols ≈ 58 bits.
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::thread_rng();
    (0..10).map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char).collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(unix)]
fn restrict(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict(_: &std::path::Path) {}
