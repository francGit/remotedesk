//! Nine-digit IDs without a server.
//!
//! The digits are a hash of the endpoint's public key. Each host publishes its
//! full key on the public BitTorrent DHT under a record whose signing key is
//! derived from the digits, so anyone who knows the digits can look it up.
//! A looked-up key is accepted only if it hashes back to the same digits, so a
//! forged record has to grind ~10^9 keys, and even then the password proof is
//! bound to the real host key, so the password never leaks.

use std::time::Duration;

use anyhow::{anyhow, Result};
use futures_lite::StreamExt;
use iroh::EndpointId;
use mainline::{async_dht::AsyncDht, Dht, MutableItem, SigningKey};

const REPUBLISH: Duration = Duration::from_secs(30 * 60);

pub fn code_for(id: &EndpointId) -> u32 {
    let h = blake3::derive_key("remotedesk short id v1", id.as_bytes());
    (u64::from_le_bytes(h[..8].try_into().unwrap()) % 1_000_000_000) as u32
}

/// "123 456 789".
pub fn format(code: u32) -> String {
    let s = format!("{code:09}");
    format!("{} {} {}", &s[0..3], &s[3..6], &s[6..9])
}

/// Nine digits, ignoring spaces and dashes; None for anything else.
pub fn parse(input: &str) -> Option<u32> {
    let digits: String = input.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (digits.len() == 9 && digits.chars().all(|c| c.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
}

fn record_key(code: u32) -> SigningKey {
    SigningKey::from_bytes(&blake3::derive_key("remotedesk short record v1", format!("{code:09}").as_bytes()))
}

pub fn start() -> Result<AsyncDht> {
    Ok(Dht::client()?.as_async())
}

/// Keeps this host's record alive on the DHT.
pub async fn publish_forever(dht: AsyncDht, id: EndpointId) {
    let key = record_key(code_for(&id));
    loop {
        let seq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(1);
        let item = MutableItem::new(key.clone(), id.as_bytes(), seq, None);
        let wait = match dht.put_mutable(item, None).await {
            Ok(_) => REPUBLISH,
            Err(e) => {
                tracing::warn!("short id publish: {e}");
                Duration::from_secs(60)
            }
        };
        tokio::time::sleep(wait).await;
    }
}

pub async fn resolve(dht: &AsyncDht, code: u32) -> Result<EndpointId> {
    let public = record_key(code).verifying_key().to_bytes();
    let mut items = dht.get_mutable(&public, None, None);
    let lookup = async {
        while let Some(item) = items.next().await {
            let Ok(bytes) = <[u8; 32]>::try_from(item.value()) else { continue };
            let Ok(id) = EndpointId::from_bytes(&bytes) else { continue };
            if code_for(&id) == code {
                return Some(id);
            }
        }
        None
    };
    tokio::time::timeout(Duration::from_secs(20), lookup)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| anyhow!("No se encontró ese ID. ¿El otro equipo está encendido con RemoteDesk abierto?"))
}
