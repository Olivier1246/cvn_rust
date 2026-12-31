//! The window's own tests: what it reads of a node, what it refuses to
//! start, and the way between the screen and the program.
//!
//! The node here is a stand-in that answers each page with what a test
//! gave it. Starting and stopping a program is tried in `runner.rs`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cvn_core::hash::sha256_hex;
use cvn_node::start::chosen::fast_miner_file_name;
use serde_json::{Map, Value, json};
use tauri::WebviewWindowBuilder;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, get_ipc_response, mock_builder, mock_context, noop_assets};
use tauri::webview::InvokeRequest;

use crate::figures::{Ask, Ports, figures, follow_url, followed};
use crate::runner::{Asked, Runner, program_name};
use crate::{FOLLOW_EVERY, Machine, ONE_RUNS_HERE, SETTINGS_FILE, saved, wired};

const ADDRESS: &str = "CVN_9444629fa0d3dcbb27dbbcbbebfd91f626984ca86cd1fbf0";
const OTHER: &str = "CVN_d825a8cb9f4dc2e5def88ac1ae0250484f43df09fa068441";
const PORTS: Ports = Ports {
    status: 18082,
    pages: 18081,
};

/// A node that answers each page with what it was given, and keeps what
/// it was asked.
#[derive(Default)]
struct StandIn {
    pages: HashMap<String, String>,
    asked: Mutex<Vec<String>>,
}

impl StandIn {
    fn with(pages: &[(&str, &str)]) -> Arc<StandIn> {
        Arc::new(StandIn {
            pages: pages
                .iter()
                .map(|(url, body)| (url.to_string(), body.to_string()))
                .collect(),
            asked: Mutex::default(),
        })
    }
}

impl Ask for StandIn {
    fn page(&self, url: &str) -> Option<Vec<u8>> {
        self.asked.lock().unwrap().push(url.to_string());
        self.pages.get(url).map(|body| body.clone().into_bytes())
    }
}

const STATUS: (&str, &str) = (
    "http://localhost:18082/status",
    r#"{"height":1917,"miner_address":"CVN_9444629fa0d3dcbb27dbbcbbebfd91f626984ca86cd1fbf0","races":14,"races_blocks":1917,"races_since":1798461502,"status":"ONLINE","tip_hash":"705b7add"}"#,
);
const MINING: (&str, &str) = (
    "http://localhost:18082/mining",
    r#"{"hashes_a_second":15230,"mining":true,"state":"UP TO DATE"}"#,
);
const NETWORK: (&str, &str) = (
    "http://localhost:18081/network",
    r#"{"network":"cvn_testnet","height":1917,"difficulty":810859,"hashrate":20793,"average_block_seconds":46.4}"#,
);
const BALANCE: (&str, &str) = (
    "http://localhost:18081/audit?address=CVN_9444629fa0d3dcbb27dbbcbbebfd91f626984ca86cd1fbf0",
    r#"{"balance":68450,"balance_units":6845000000000,"exists":true}"#,
);

#[test]
fn the_figures_are_the_nodes_own_read_from_its_four_pages() {
    let node = StandIn::with(&[STATUS, MINING, NETWORK, BALANCE]);
    assert_eq!(
        figures(&*node, &PORTS, ""),
        json!({
            "node": true,
            "height": 1917,
            "tip": "705b7add",
            "mining_to": ADDRESS,
            "tells_speed": true,
            "speed": 15230,
            "mining": true,
            "state": "UP TO DATE",
            "network": "cvn_testnet",
            "difficulty": 810859,
            "network_speed": 20793,
            "block_seconds": 46.4,
            "balance": "68450",
            "balance_of": ADDRESS,
        })
    );
}

#[test]
fn with_no_node_on_this_machine_nothing_else_is_asked() {
    let node = StandIn::with(&[]);
    assert_eq!(figures(&*node, &PORTS, ADDRESS), json!({ "node": false }));
    assert_eq!(
        *node.asked.lock().unwrap(),
        ["http://localhost:18082/status"]
    );
}

/// A miner of release candidate 25 or earlier has no `/mining`: the
/// window shows what there is and says the speed is not told.
#[test]
fn a_miner_of_an_earlier_release_is_shown_without_its_speed() {
    let node = StandIn::with(&[STATUS, NETWORK, BALANCE]);
    let shown = figures(&*node, &PORTS, "");
    assert_eq!(shown["node"], true);
    assert_eq!(shown["height"], 1917);
    assert_eq!(shown["tells_speed"], false);
    assert_eq!(shown["speed"], Value::Null);
    assert_eq!(shown["state"], Value::Null);
    assert_eq!(shown["balance"], "68450");
}

/// A node asked from this machine names the address it mines to, and
/// that is the balance shown. One that names none (it mines to nothing,
/// or keeps it to itself) is asked for the address in the window's field,
/// and only if that is an address: nothing else a person typed is put
/// into a page's address.
#[test]
fn the_balance_shown_is_of_the_address_mined_to_or_else_the_one_in_the_field() {
    let no_address = (
        STATUS.0,
        r#"{"height":5,"miner_address":"","status":"ONLINE","tip_hash":"ab"}"#,
    );
    let others_balance = (
        "http://localhost:18081/audit?address=CVN_d825a8cb9f4dc2e5def88ac1ae0250484f43df09fa068441",
        r#"{"balance":0.5,"balance_units":50000000,"exists":true}"#,
    );
    let node = StandIn::with(&[no_address, others_balance]);
    let shown = figures(&*node, &PORTS, &format!(" {OTHER} "));
    assert_eq!(shown["balance"], "0.5");
    assert_eq!(shown["balance_of"], OTHER);
    assert_eq!(shown["mining_to"], "");

    let node = StandIn::with(&[no_address, others_balance]);
    let shown = figures(&*node, &PORTS, "not an address&x=1");
    assert_eq!(shown["balance"], Value::Null);
    let asked = node.asked.lock().unwrap();
    assert!(
        asked.iter().all(|url| !url.contains("audit")),
        "nothing typed is sent on: {asked:?}"
    );
}

/// What is asked for to mine alone, with nothing else chosen.
fn alone(address: &str, threads: u32) -> Asked {
    Asked {
        address: address.to_string(),
        threads,
        ..Asked::default()
    }
}

fn machine_in(folder: &std::path::Path, node: Arc<StandIn>) -> Arc<Machine> {
    Arc::new(Machine {
        runner: Runner::default(),
        ask: node,
        ports: PORTS,
        network: "cvn_testnet".to_string(),
        work_port: 18083,
        problem: None,
        passed_on: Vec::new(),
        beside: folder.to_path_buf(),
        started_in: folder.to_path_buf(),
        cores: 8,
        asking: AtomicBool::new(false),
        at_pool: Default::default(),
        at_node: Default::default(),
        running_pool: Default::default(),
        following: Default::default(),
        kept: Default::default(),
    })
}

#[test]
fn the_window_keeps_its_own_settings_and_reads_the_miners_address_once() {
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(saved(folder.path()), Asked::default());
    // The address a person already mines to from this folder is offered.
    std::fs::write(
        folder.path().join("miner_config.json"),
        format!("{{\"miner_address\": \"{OTHER}\"}}"),
    )
    .unwrap();
    assert_eq!(saved(folder.path()), alone(OTHER, 0));
    // The window's own settings come first once there are any.
    std::fs::write(
        folder.path().join(SETTINGS_FILE),
        format!("{{\"address\": \"{ADDRESS}\", \"threads\": 6}}"),
    )
    .unwrap();
    assert_eq!(saved(folder.path()), alone(ADDRESS, 6));
    // And the pool, the trusted node, the miner and the fast miner's place
    // last used.
    std::fs::write(
        folder.path().join(SETTINGS_FILE),
        format!(
            "{{\"address\": \"{ADDRESS}\", \"threads\": 2, \"pool\": \"pool.example\", \"trusted_node\": \"node.example\", \"miner\": \"xmrig\", \"fast_miner_path\": \"/opt/xmrig\"}}"
        ),
    )
    .unwrap();
    assert_eq!(
        saved(folder.path()),
        Asked {
            pool: "pool.example".to_string(),
            trusted_node: "node.example".to_string(),
            miner: "xmrig".to_string(),
            fast_miner_path: "/opt/xmrig".to_string(),
            ..alone(ADDRESS, 2)
        }
    );
    // The miner's file is as it was: the window never writes it.
    assert_eq!(
        std::fs::read_to_string(folder.path().join("miner_config.json")).unwrap(),
        format!("{{\"miner_address\": \"{OTHER}\"}}")
    );
}

#[test]
fn nothing_is_started_without_the_miner_or_beside_one_that_runs_here() {
    let folder = tempfile::tempdir().unwrap();
    // No miner beside the window.
    let machine = machine_in(folder.path(), StandIn::with(&[]));
    let missing = machine.start(&alone(ADDRESS, 0)).unwrap_err();
    assert!(
        missing.contains(program_name()) && missing.contains("was not found"),
        "{missing}"
    );
    // The address is looked at before the miner is looked for.
    let refused = machine.start(&alone("CVN_nothing", 0)).unwrap_err();
    assert!(refused.contains("is not a CVN address"), "{refused}");

    // A miner beside the window, and one already answering here that this
    // window did not start: nothing is started, and nothing is kept.
    std::fs::write(folder.path().join(program_name()), b"").unwrap();
    let machine = machine_in(folder.path(), StandIn::with(&[STATUS]));
    assert_eq!(
        machine.start(&alone(ADDRESS, 0)).unwrap_err(),
        ONE_RUNS_HERE
    );
    assert!(!machine.runner.running());
    assert!(!folder.path().join(SETTINGS_FILE).exists());

    // A window started for a network that is none starts nothing.
    let mut odd = Arc::try_unwrap(machine_in(folder.path(), StandIn::with(&[])))
        .unwrap_or_else(|_| panic!("held once"));
    odd.problem = Some("This window was started for a network it does not know".to_string());
    assert!(
        odd.start(&alone(ADDRESS, 0))
            .unwrap_err()
            .contains("does not know")
    );
}

/// The screen asks every second or so, and waits for each answer: with
/// no node on this machine the answer that there is none must come at
/// once, or the miner's lines and a followed node's figures come late.
#[test]
fn that_no_node_runs_here_is_known_at_once() {
    // A port nothing listens on: one that was just given back.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let ports = Ports {
        status: port,
        pages: port,
    };
    let begun = Instant::now();
    assert_eq!(
        figures(&crate::figures::OverHttp, &ports, ""),
        json!({ "node": false })
    );
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(1), "it took {took:?}");
}

const SEED: &str = "https://seed.example";
const SEEDS_NETWORK: (&str, &str) = (
    "https://seed.example/network",
    r#"{"network":"cvn_testnet","height":1997,"difficulty":1024067,"hashrate":22626,"average_block_seconds":45.5}"#,
);
const SEEDS_BALANCE: (&str, &str) = (
    "https://seed.example/audit?address=CVN_9444629fa0d3dcbb27dbbcbbebfd91f626984ca86cd1fbf0",
    r#"{"balance":68450,"balance_units":6845000000000,"exists":true}"#,
);

#[test]
fn a_node_to_follow_is_a_machines_name_and_nothing_more() {
    // A name alone is asked over TLS; with a port it is a node's own
    // port, which speaks plainly; and a whole address is taken as given.
    for (typed, asked) in [
        ("seed.example", "https://seed.example"),
        (" 207.148.67.11:18081 ", "http://207.148.67.11:18081"),
        ("https://seed.example/", "https://seed.example"),
        ("http://seed.example:18081", "http://seed.example:18081"),
        ("HTTPS://Seed.Example", "https://Seed.Example"),
    ] {
        assert_eq!(follow_url(typed).as_deref(), Ok(asked), "{typed}");
    }
    for odd in [
        "seed.example/network",
        "https://seed.example/x?y=1",
        "ftp://seed.example",
        "--network",
        "seed example",
        "someone@seed.example",
        "https://",
    ] {
        let refused = follow_url(odd).unwrap_err();
        assert!(
            refused.contains("is not a node's address"),
            "{odd}: {refused}"
        );
    }
}

#[test]
fn a_followed_nodes_figures_are_its_own_word_for_the_windows_network() {
    let node = StandIn::with(&[SEEDS_NETWORK, SEEDS_BALANCE]);
    let told = followed(&*node, SEED, "cvn_testnet", ADDRESS);
    assert_eq!(told["answered"], true);
    assert_eq!(told["problem"], Value::Null);
    assert_eq!(told["height"], 1997);
    assert_eq!(told["difficulty"], 1024067);
    assert_eq!(told["network_speed"], 22626);
    assert_eq!(told["balance"], "68450");
    assert_eq!(told["balance_of"], ADDRESS);

    // What is no address is not sent to the node, and no balance is shown.
    let node = StandIn::with(&[SEEDS_NETWORK]);
    let told = followed(&*node, SEED, "cvn_testnet", "CVN_nothing <script>");
    assert_eq!(told["height"], 1997);
    assert_eq!(told["balance"], Value::Null);
    assert_eq!(
        *node.asked.lock().unwrap(),
        ["https://seed.example/network"]
    );

    // A node of another network is said to be one, its figures are not
    // shown, and it is asked for nothing more.
    let node = StandIn::with(&[SEEDS_NETWORK, SEEDS_BALANCE]);
    let told = followed(&*node, SEED, "devnet", ADDRESS);
    assert_eq!(told["answered"], true);
    let problem = told["problem"].as_str().expect("a problem");
    assert!(
        problem.contains("cvn_testnet") && problem.contains("devnet"),
        "{problem}"
    );
    assert_eq!(told["height"], Value::Null);
    assert_eq!(told["balance"], Value::Null);
    assert_eq!(node.asked.lock().unwrap().len(), 1);

    // A node that does not answer, or answers with what is no page of a
    // node, is said not to have answered.
    let silent = followed(&*StandIn::with(&[]), SEED, "cvn_testnet", ADDRESS);
    assert_eq!(silent, json!({ "answered": false }));
    let other = StandIn::with(&[("https://seed.example/network", "<html>hello</html>")]);
    assert_eq!(
        followed(&*other, SEED, "cvn_testnet", ADDRESS),
        json!({ "answered": false })
    );
}

#[test]
fn a_followed_node_is_asked_seldom_and_its_last_word_is_shown() {
    let folder = tempfile::tempdir().unwrap();
    let node = StandIn::with(&[SEEDS_NETWORK, SEEDS_BALANCE]);
    let machine = machine_in(folder.path(), Arc::clone(&node));
    let start = Instant::now();

    // Nothing to follow: nothing is due, and the screen is told nothing.
    assert!(machine.follow_due("", ADDRESS, start).is_none());
    assert!(!folder.path().join(SETTINGS_FILE).exists());
    assert_eq!(machine.now(ADDRESS, "", 0)["followed"], Value::Null);
    // What is no node's address is never asked, and the screen is told why.
    assert!(
        machine
            .follow_due("seed.example/x", ADDRESS, start)
            .is_none()
    );
    let problem = machine.now(ADDRESS, "seed.example/x", 0)["followed"]["problem"].clone();
    assert!(
        problem
            .as_str()
            .unwrap()
            .contains("is not a node's address"),
        "{problem}"
    );

    // Due once, and not again until the time between askings has passed.
    let first = machine.follow_due("seed.example", ADDRESS, start).unwrap();
    assert!(
        machine
            .follow_due("seed.example", ADDRESS, start + Duration::from_secs(1))
            .is_none()
    );
    // Before the answer has come the screen is told it is being asked.
    assert_eq!(
        machine.now(ADDRESS, "seed.example", 0)["followed"],
        json!({ "of": "seed.example", "asking": true })
    );
    machine.ask_followed("seed.example", ADDRESS, first);
    let told = machine.now(ADDRESS, "seed.example", 0)["followed"].clone();
    assert_eq!(told["of"], "seed.example");
    assert_eq!(told["height"], 1997);
    assert_eq!(told["balance"], "68450");
    assert!(
        machine
            .follow_due("seed.example", ADDRESS, start + FOLLOW_EVERY)
            .is_some()
    );
    // Another node, or another address, is asked at once, and the first
    // node's word is not shown as the second's.
    assert!(
        machine
            .follow_due("other.example", ADDRESS, start + FOLLOW_EVERY)
            .is_some()
    );
    assert_eq!(
        machine.now(ADDRESS, "other.example", 0)["followed"],
        json!({ "of": "other.example", "asking": true })
    );

    // A node that answered is kept for the next time, beside what a
    // start kept, and a start keeps it in turn.
    assert_eq!(machine.settings()["follow"], "seed.example");
    assert_eq!(
        std::fs::read_to_string(folder.path().join(SETTINGS_FILE))
            .unwrap()
            .matches("seed.example")
            .count(),
        1
    );
}

#[test]
fn an_older_asking_never_overwrites_a_newer_one_and_clearing_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let node = StandIn::with(&[SEEDS_NETWORK, SEEDS_BALANCE]);
    let machine = machine_in(folder.path(), Arc::clone(&node));
    let start = Instant::now();

    // A half-typed name is asked first, then the real node is typed and
    // answers before the older asking finishes.
    let older = machine.follow_due("seed", ADDRESS, start).unwrap();
    let newer = machine.follow_due("seed.example", ADDRESS, start).unwrap();
    machine.ask_followed("seed.example", ADDRESS, newer);
    machine.ask_followed("seed", ADDRESS, older);
    let told = machine.now(ADDRESS, "seed.example", 0)["followed"].clone();
    assert_eq!(told["of"], "seed.example");
    assert_eq!(told["height"], 1997);
    assert_eq!(machine.settings()["follow"], "seed.example");

    // Clearing the field while an asking is in flight clears what was
    // saved, and the late answer does not put the old node back.
    let pending = machine
        .follow_due("seed.example", ADDRESS, start + FOLLOW_EVERY)
        .unwrap();
    assert!(
        machine
            .follow_due("", ADDRESS, start + FOLLOW_EVERY)
            .is_none()
    );
    assert_eq!(machine.settings()["follow"], "");
    assert_eq!(machine.now(ADDRESS, "", 0)["followed"], Value::Null);
    machine.ask_followed("seed.example", ADDRESS, pending);
    assert_eq!(machine.settings()["follow"], "");
    assert_eq!(machine.now(ADDRESS, "", 0)["followed"], Value::Null);
}

/// The pool the screen is told this window's miner mines at.
fn now_pool(machine: &Machine) -> String {
    machine.now("", "", 0)["pool"]
        .as_str()
        .unwrap_or("?")
        .to_string()
}

#[test]
fn the_fast_miner_is_looked_for_where_the_miner_looks_and_a_place_given_must_be_a_file() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join(program_name()), b"").unwrap();
    let machine = machine_in(folder.path(), StandIn::with(&[]));
    assert_eq!(machine.settings()["fast_miner_found"], false);
    // No miner of this window runs, so it mines at no pool.
    assert_eq!(now_pool(&machine), "");

    // A place that is a whole path and no file starts nothing.
    let nowhere = folder.path().join("nowhere").join("xmrig.exe");
    let refused = machine
        .start(&Asked {
            miner: "xmrig".to_string(),
            fast_miner_path: nowhere.to_string_lossy().into_owned(),
            ..alone(ADDRESS, 0)
        })
        .unwrap_err();
    assert!(refused.contains("There is no file at"), "{refused}");
    assert!(!machine.runner.running());
    assert!(!folder.path().join(SETTINGS_FILE).exists());

    // Unpacked into `xmrig-cvn` beside the miner, it is found.
    let unpacked = folder.path().join("xmrig-cvn");
    std::fs::create_dir(&unpacked).unwrap();
    std::fs::write(unpacked.join(fast_miner_file_name()), b"").unwrap();
    assert_eq!(machine.settings()["fast_miner_found"], true);
}

/// The five calls, as the screen makes them: the name in `calls.js`, the
/// command in `main.rs`, and the names handed over.
const CALLS: [(&str, &str, &[&str]); 5] = [
    ("WindowSettings", "window_settings", &[]),
    (
        "StartMiner",
        "start_miner",
        &[
            "address",
            "threads",
            "pool",
            "trustedNode",
            "runPool",
            "poolFeePercent",
            "miner",
            "fastMinerPath",
        ],
    ),
    ("StopMiner", "stop_miner", &[]),
    ("MinerNow", "miner_now", &["address", "follow", "after"]),
    ("CheckPoolPort", "check_pool_port", &["host"]),
];

fn read_beside(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
}

/// `calls.js` is read as text: each of its functions makes the command
/// the table names, handing over the names the command takes, and there
/// is no call the table does not have.
#[test]
fn the_screen_calls_the_four_commands_by_their_names() {
    let calls = read_beside("../src/calls.js");
    for (function, command, names) in CALLS {
        let (_, body) = calls
            .split_once(&format!("export function {function}("))
            .unwrap_or_else(|| panic!("{function} is in calls.js"));
        let body = &body[..body.find("\n}").expect("the function's end")];
        let handed = if names.is_empty() {
            format!("invoke('{command}')")
        } else {
            format!("invoke('{command}', {{ {} }})", names.join(", "))
        };
        assert!(body.contains(&handed), "{function}: {body}");
    }
    assert_eq!(calls.matches("invoke('").count(), CALLS.len());
}

/// Each call made through the real commands, as the screen makes them: a
/// window of Tauri's test runtime and the same `wired` that `main` uses.
#[test]
fn the_four_commands_answer_through_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let machine = machine_in(
        folder.path(),
        StandIn::with(&[STATUS, MINING, NETWORK, BALANCE]),
    );
    machine.runner.say("a line the miner said");
    let app = wired(mock_builder(), machine)
        .build(mock_context(noop_assets()))
        .expect("the app");
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("the window");
    let call = |command: &str, body: Value| {
        let Value::Object(body): Value = body else {
            panic!("an object");
        };
        let body: Map<String, Value> = body;
        get_ipc_response(
            &window,
            InvokeRequest {
                cmd: command.to_string(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: InvokeBody::Json(Value::Object(body)),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        )
    };
    let text = |answered: tauri::ipc::InvokeResponseBody| -> Value {
        let text: String = answered.deserialize().expect("text");
        serde_json::from_str(&text).expect("JSON")
    };

    let settings = text(call("window_settings", json!({})).expect("settings"));
    assert_eq!(settings["network"], "cvn_testnet");
    assert_eq!(settings["cores"], 8);
    assert_eq!(settings["miner_found"], false);
    assert_eq!(settings["address"], "");
    assert_eq!(settings["pool"], "");
    assert_eq!(settings["trusted_node"], "");
    assert_eq!(settings["run_pool"], false);
    assert_eq!(settings["pool_fee_percent"], 0);
    assert_eq!(settings["work_port"], 18083);
    assert_eq!(settings["follow"], "");
    assert_eq!(settings["miner"], "");
    assert_eq!(settings["fast_miner_found"], false);

    let now = text(
        call(
            "miner_now",
            json!({ "address": "", "follow": "", "after": 0 }),
        )
        .expect("now"),
    );
    assert_eq!(now["running"], false);
    assert_eq!(now["speed"], 15230);
    assert_eq!(now["lines"], json!(["a line the miner said"]));
    assert_eq!(now["next"], 1);
    let later = text(
        call(
            "miner_now",
            json!({ "address": "", "follow": "", "after": 1 }),
        )
        .expect("now"),
    );
    assert_eq!(later["lines"], json!([]));

    // A refusal comes back as the command's fault, in the window's words.
    let refused = call(
        "start_miner",
        json!({ "address": "CVN_nothing", "threads": 0, "pool": "", "trustedNode": "", "runPool": false, "poolFeePercent": 0, "miner": "", "fastMinerPath": "" }),
    )
    .expect_err("refused");
    assert!(
        refused.to_string().contains("is not a CVN address"),
        "{refused}"
    );
    // Port check rejects an empty or malformed host before opening a socket.
    let bad_host =
        call("check_pool_port", json!({ "host": "bad host/path" })).expect_err("refused");
    assert!(
        bad_host.to_string().contains("public IP address"),
        "{bad_host}"
    );
    let stopped: bool = call("stop_miner", json!({}))
        .expect("stopped")
        .deserialize()
        .expect("yes or no");
    assert!(!stopped, "there was none to stop");
}

/// Every file under a folder of the screen (`miner-window`), as
/// `folder/name` with `/` between, whatever the system writes.
fn files_under(folder: &str) -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(folder);
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))
    {
        let entry = entry.expect("an entry of the folder");
        let name = format!("{folder}/{}", entry.file_name().to_string_lossy());
        if entry.file_type().expect("what the entry is").is_dir() {
            found.extend(files_under(&name));
        } else {
            found.push(name);
        }
    }
    found
}

/// `cargo build` packs whatever `dist` holds and builds no screen itself.
/// So a screen changed and not built again would be carried by the
/// program unseen. `npm run build` notes the sum of every file the screen
/// is built from, and of every file it built, in `built_from.json`
/// (`stamp.mjs`); here the same sums are worked out again, as the
/// wallet's window does for its screen.
#[test]
fn the_built_screen_is_built_from_the_screen_as_it_stands() {
    let noted: BTreeMap<String, String> =
        serde_json::from_str(&read_beside("../built_from.json")).expect("built_from.json");
    let mut files: Vec<String> = [
        "index.html",
        "package.json",
        "package-lock.json",
        "vite.config.js",
    ]
    .map(str::to_string)
    .into();
    files.extend(files_under("src"));
    let built = files_under("dist");
    assert!(
        built.contains(&"dist/index.html".to_string())
            && built.iter().any(|file| file.ends_with(".js")),
        "the built screen is not whole: {built:?}"
    );
    files.extend(built);
    let mut as_it_stands = BTreeMap::new();
    for file in files {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(&file);
        let raw = std::fs::read(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()));
        let mut same_ends = Vec::with_capacity(raw.len());
        for (at, byte) in raw.iter().enumerate() {
            if *byte == b'\r' && raw.get(at + 1) == Some(&b'\n') {
                continue;
            }
            same_ends.push(*byte);
        }
        as_it_stands.insert(file, sha256_hex(&same_ends));
    }
    assert_eq!(
        noted, as_it_stands,
        "the screen was changed and not built again: run `npm run build` in miner-window"
    );
}
