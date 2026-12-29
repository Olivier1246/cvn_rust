//! What the window shows of the node on this machine, read from the
//! node's own pages as any program on this machine may read them.
//!
//! The window takes the node's word for all of it and works nothing out:
//! the height and the address mined to from `/status`, the speed and the
//! miner's state from `/mining`, the network's figures from `/network`,
//! and a balance from `/audit`. A miner of an earlier release has no
//! `/mining`, and then the window says the speed is not told.

use std::time::Duration;

use cvn_core::address::looks_like_address;
use cvn_core::amount::format_units;
use serde_json::{Value, json};

/// How long a page of the node on this machine is waited for.
const WITHIN: Duration = Duration::from_secs(3);
/// The most that is read of one page.
const AT_MOST: u64 = 1 << 20;

/// The way to a page.
pub trait Ask: Send + Sync {
    /// The page, where it was answered with "200".
    fn page(&self, url: &str) -> Option<Vec<u8>>;
}

/// Pages asked over HTTP, as the wallet asks them.
pub struct OverHttp;

impl Ask for OverHttp {
    fn page(&self, url: &str) -> Option<Vec<u8>> {
        let (status, body, _whole) = cvn_net::wallet_web::get(url, WITHIN, AT_MOST)?;
        (status == 200).then_some(body)
    }
}

/// The two ports of a node on this machine that the window reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    /// Where the node tells its own state (`/status`, `/mining`).
    pub status: u16,
    /// Where its pages are (`/network`, `/audit`).
    pub pages: u16,
}

impl Ports {
    pub fn status_url(&self) -> String {
        format!("http://localhost:{}/status", self.status)
    }
}

/// The figures of the node on this machine, for the screen. `address` is
/// the one in the window's field, whose balance is shown where the node
/// names no address of its own.
pub fn figures(ask: &dyn Ask, ports: &Ports, address: &str) -> Value {
    let read = |url: String| -> Option<Value> { serde_json::from_slice(&ask.page(&url)?).ok() };
    let Some(status) = read(ports.status_url()) else {
        return json!({ "node": false });
    };
    let mining = read(format!("http://localhost:{}/mining", ports.status));
    let pages = format!("http://localhost:{}", ports.pages);
    let network = read(format!("{pages}/network")).unwrap_or(Value::Null);
    let mining_to = status["miner_address"].as_str().unwrap_or("").trim();
    let balance_of = if mining_to.is_empty() {
        address.trim()
    } else {
        mining_to
    };
    // Only what is an address goes into the page's address: nothing a
    // person typed is sent on otherwise.
    let balance = looks_like_address(balance_of)
        .then(|| read(format!("{pages}/audit?address={balance_of}")))
        .flatten()
        .and_then(|audit| audit["balance_units"].as_i64())
        .map(format_units);
    let told = |name: &str| {
        mining
            .as_ref()
            .map_or(Value::Null, |told| told[name].clone())
    };
    json!({
        "node": true,
        "height": status["height"],
        "tip": status["tip_hash"],
        "mining_to": mining_to,
        "tells_speed": mining.is_some(),
        "speed": told("hashes_a_second"),
        "mining": told("mining"),
        "state": told("state"),
        "network": network["network"],
        "difficulty": network["difficulty"],
        "network_speed": network["hashrate"],
        "block_seconds": network["average_block_seconds"],
        "balance": balance,
        "balance_of": balance_of,
    })
}
