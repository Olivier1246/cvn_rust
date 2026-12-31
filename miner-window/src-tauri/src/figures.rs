//! What the window shows of the node on this machine, read from the
//! node's own pages as any program on this machine may read them.
//!
//! The window takes the node's word for all of it and works nothing out:
//! the height and the address mined to from `/status`, the speed and the
//! miner's state from `/mining`, the network's figures from `/network`,
//! and a balance from `/audit`. A miner of an earlier release has no
//! `/mining`, and then the window says the speed is not told.
//!
//! A node elsewhere that its owner trusts can be followed too
//! (`followed`): the network's figures and a balance, from that node's
//! public pages, shown as that node's word where no node runs here.

use std::time::Duration;

use cvn_core::address::looks_like_address;
use cvn_core::amount::format_units;

use crate::runner::looks_like_a_machine;
use serde_json::{Value, json};

/// How long a page of the node on this machine is waited for.
const WITHIN: Duration = Duration::from_secs(3);
/// The most that is read of one page.
const AT_MOST: u64 = 1 << 20;
/// How long a page of a node elsewhere is waited for.
const WITHIN_ELSEWHERE: Duration = Duration::from_secs(8);

/// The way to a page.
pub trait Ask: Send + Sync {
    /// The page, where it was answered with "200".
    fn page(&self, url: &str) -> Option<Vec<u8>>;
    /// A page of a node elsewhere, asked where it is and nowhere it
    /// points to: an answer that sends the asker on is no answer.
    fn page_elsewhere(&self, url: &str) -> Option<Vec<u8>> {
        self.page(url)
    }
}

/// Pages asked over HTTP, as the wallet asks them.
pub struct OverHttp;

/// How long a port of this machine is given to take a connection. One
/// that is listened on takes it in far less; one that is not may leave
/// the asker waiting, and the screen with it.
const PORT_WITHIN: Duration = Duration::from_millis(200);

/// Whether anything listens on a port of this machine, by either of the
/// machine's own numbers.
fn listened_on(port: u16) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
    [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ]
    .iter()
    .any(|at| TcpStream::connect_timeout(at, PORT_WITHIN).is_ok())
}

/// The port in the address of a page of this machine's node, as
/// [`Ports`] and [`figures`] write them.
fn local_port(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://localhost:")?;
    rest.split('/').next()?.parse().ok()
}

impl Ask for OverHttp {
    fn page(&self, url: &str) -> Option<Vec<u8>> {
        // With no node here that is known at once, and no page is asked.
        if local_port(url).is_some_and(|port| !listened_on(port)) {
            return None;
        }
        let (status, body, _whole) = cvn_net::wallet_web::get(url, WITHIN, AT_MOST)?;
        (status == 200).then_some(body)
    }

    fn page_elsewhere(&self, url: &str) -> Option<Vec<u8>> {
        let (status, body, whole) =
            cvn_net::wallet_web::get_where_asked(url, WITHIN_ELSEWHERE, AT_MOST)?;
        (status == 200 && whole).then_some(body)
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

/// Where a node to follow is asked, from what was typed: a machine's name
/// alone is asked over TLS, as a node behind a name is reached; a name
/// with a port is a node's own port, which speaks plainly; and an address
/// that says which of the two is taken at its word. Only a machine is
/// named: no page, no question and no name to sign in with.
pub fn follow_url(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    let lower = typed.to_ascii_lowercase();
    let (said, rest) = if lower.starts_with("https://") {
        (Some("https"), &typed["https://".len()..])
    } else if lower.starts_with("http://") {
        (Some("http"), &typed["http://".len()..])
    } else {
        (None, typed)
    };
    let machine = rest.strip_suffix('/').unwrap_or(rest);
    // A number of the newer kind is written between brackets, as in any
    // address of a page: without them its last part reads as a port.
    let bare_colons = !machine.starts_with('[') && machine.matches(':').count() > 1;
    if !looks_like_a_machine(machine) || bare_colons {
        return Err(format!(
            "{typed} is not a node's address. Give the name of the node's machine, such as seed.example, or its name and port, such as seed.example:18081."
        ));
    }
    let with_port = machine.rsplit_once(':').is_some_and(|(_, port)| {
        !port.is_empty() && port.bytes().all(|digit| digit.is_ascii_digit())
    });
    let scheme = said.unwrap_or(if with_port { "http" } else { "https" });
    Ok(format!("{scheme}://{machine}"))
}

/// What a node elsewhere says, for the screen: the network's figures and
/// the balance of `address`, from its public pages at `base`. It is that
/// node's word and is shown as such. A node of another network than the
/// window's is said to be one, and nothing more is asked of it.
pub fn followed(ask: &dyn Ask, base: &str, network: &str, address: &str) -> Value {
    let read =
        |url: String| -> Option<Value> { serde_json::from_slice(&ask.page_elsewhere(&url)?).ok() };
    let told = read(format!("{base}/network"));
    let Some(theirs) = told.as_ref().and_then(|told| told["network"].as_str()) else {
        return json!({ "answered": false });
    };
    let told = told.as_ref().expect("read above");
    if theirs != network {
        // The name is the node's own text: it is shown only where it is
        // written as a network's name is.
        let named = theirs.len() <= 40
            && theirs
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-');
        let theirs = if named { theirs } else { "another network" };
        return json!({
            "answered": true,
            "problem": format!(
                "This node is on {theirs}, and this window is for {network}. Its figures are not shown."
            ),
        });
    }
    let address = address.trim();
    // Only what is an address is sent to the node.
    let balance = looks_like_address(address)
        .then(|| read(format!("{base}/audit?address={address}")))
        .flatten()
        .and_then(|audit| audit["balance_units"].as_i64())
        .map(format_units);
    json!({
        "answered": true,
        "height": told["height"],
        "difficulty": told["difficulty"],
        "network_speed": told["hashrate"],
        "block_seconds": told["average_block_seconds"],
        "balance": balance,
        "balance_of": address,
    })
}
