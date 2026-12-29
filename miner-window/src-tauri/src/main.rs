//! The Covenant Standard (CVN) miner in a window.
//!
//! A program of its own, for someone who has never opened a terminal: it
//! takes an address, starts `cvn_miner` to mine to it alone, shows how the
//! mining goes, and stops the miner. It holds no rule of the chain and no
//! key. Everything that decides what a block is stays in `cvn_miner`, the
//! tested program, which this one starts as a terminal would
//! (`runner.rs`) and reads as any program on this machine may
//! (`figures.rs`).
//!
//! This is the first step of the mining app (planned 29 December 2026):
//! mining alone, on Windows. Mining at a pool, the fast miner's choice, a
//! trusted node and a pool of one's own come after it.

// A program with a window opens no terminal beside it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod figures;
mod runner;
#[cfg(test)]
mod wiring;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cvn_node::start::chosen::requested_network_name;
use cvn_node::start::places::select_network;
use serde_json::{Value, json};
use tauri::{Manager, State};

use figures::{Ask, OverHttp, Ports, figures};
use runner::{Runner, command_line, find_miner, program_name};

/// The window's own settings, in the folder it was started in: the
/// address last mined to and the threads last asked for.
pub const SETTINGS_FILE: &str = "miner_window.json";
/// The miner's settings file, read for the address a person already
/// mines to from this folder, and never written.
const MINERS_SETTINGS_FILE: &str = "miner_config.json";

/// What the screen is told of an asking that came while the last was
/// still going. The screen keeps the figures it has.
pub const STILL_ASKING: &str =
    "the miner is still being asked, and this asking was not begun beside that one";

/// What is said to someone who starts a miner while one runs here that
/// this window did not start.
pub const ONE_RUNS_HERE: &str = "A miner is already running on this machine, started outside this window. Its figures are shown here. Stop it where it was started before starting one here.";

/// What the window works with.
pub struct Machine {
    pub runner: Runner,
    /// The way to the pages of the node on this machine.
    pub ask: Arc<dyn Ask>,
    pub ports: Ports,
    /// The network's name, for the screen.
    pub network: String,
    /// Why the window cannot mine as it was started, if it cannot.
    pub problem: Option<String>,
    /// What this program was started with, passed on to the miner.
    pub passed_on: Vec<String>,
    /// The folder this program's own file is in.
    pub beside: PathBuf,
    /// The folder this program was started in.
    pub started_in: PathBuf,
    /// How many threads this machine has.
    pub cores: usize,
    /// Whether the node is being asked for its figures now.
    pub asking: AtomicBool,
}

/// The address and the threads last used here: the window's own settings
/// first, and with none of them the address the miner's settings hold.
pub fn saved(folder: &Path) -> (String, u32) {
    let read = |name: &str| -> Option<Value> {
        serde_json::from_slice(&std::fs::read(folder.join(name)).ok()?).ok()
    };
    if let Some(own) = read(SETTINGS_FILE) {
        let threads = own["threads"]
            .as_u64()
            .and_then(|threads| u32::try_from(threads).ok());
        return (
            own["address"].as_str().unwrap_or("").to_string(),
            threads.unwrap_or(0),
        );
    }
    let miners = read(MINERS_SETTINGS_FILE);
    let address = miners
        .as_ref()
        .and_then(|miners| miners["miner_address"].as_str())
        .unwrap_or("");
    (address.to_string(), 0)
}

impl Machine {
    /// What the screen shows before anything is started.
    pub fn settings(&self) -> Value {
        let (address, threads) = saved(&self.started_in);
        json!({
            "address": address,
            "threads": threads,
            "cores": self.cores,
            "network": self.network,
            "problem": self.problem,
            "miner_found": find_miner(&self.beside, &self.started_in).is_some(),
            "miner_name": program_name(),
        })
    }

    /// Starts the miner to mine alone to an address.
    pub fn start(&self, address: &str, threads: u32) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        let args = command_line(&self.passed_on, address, threads)?;
        let program = find_miner(&self.beside, &self.started_in).ok_or_else(|| {
            format!(
                "{} was not found beside this program. Keep the two in one folder, as the release package holds them.",
                program_name()
            )
        })?;
        // A node that answers here and is not this window's is someone's
        // running miner: a second one in the same folder would be refused
        // the chain file, and one elsewhere the ports.
        if !self.runner.running() && self.ask.page(&self.ports.status_url()).is_some() {
            return Err(ONE_RUNS_HERE.to_string());
        }
        // The miner runs where its chain is kept: beside itself in a
        // package, and in the folder of the source where it was built.
        let folder = if program.parent() == Some(self.beside.as_path()) {
            &self.beside
        } else {
            &self.started_in
        };
        self.runner
            .say(&format!("Starting {} {}", program_name(), args.join(" ")));
        self.runner.start(&program, folder, &args)?;
        // What was typed is kept only once it has started a miner.
        let kept = json!({ "address": address.trim(), "threads": threads });
        let _ = std::fs::write(self.started_in.join(SETTINGS_FILE), format!("{kept:#}\n"));
        Ok(())
    }

    /// How things stand now: whether this window's miner runs, the node's
    /// figures, and the miner's lines numbered `after` and later.
    pub fn now(&self, address: &str, after: u64) -> Value {
        let mut now = figures(&*self.ask, &self.ports, address);
        let (next, lines) = self.runner.lines_after(after);
        now["running"] = json!(self.runner.running());
        now["next"] = json!(next);
        now["lines"] = json!(lines);
        now
    }
}

/// Has the machine answer away from the thread the window is drawn on.
async fn answered<T: Send + 'static>(
    machine: &Arc<Machine>,
    question: impl FnOnce(&Machine) -> T + Send + 'static,
) -> Result<T, String> {
    let machine = Arc::clone(machine);
    tauri::async_runtime::spawn_blocking(move || question(&machine))
        .await
        .map_err(|fault| fault.to_string())
}

#[tauri::command]
async fn window_settings(machine: State<'_, Arc<Machine>>) -> Result<String, String> {
    answered(&machine, |machine| machine.settings().to_string()).await
}

#[tauri::command]
async fn start_miner(
    machine: State<'_, Arc<Machine>>,
    address: String,
    threads: u32,
) -> Result<(), String> {
    answered(&machine, move |machine| machine.start(&address, threads)).await?
}

#[tauri::command]
async fn stop_miner(machine: State<'_, Arc<Machine>>) -> Result<bool, String> {
    answered(&machine, |machine| machine.runner.stop()).await
}

/// The screen asks this every second or so without waiting for the last
/// answer: an asking that comes while one is going is not begun.
#[tauri::command]
async fn miner_now(
    machine: State<'_, Arc<Machine>>,
    address: String,
    after: u64,
) -> Result<String, String> {
    answered(&machine, move |machine| {
        if machine.asking.swap(true, Ordering::SeqCst) {
            return Err(STILL_ASKING.to_string());
        }
        let now = machine.now(&address, after).to_string();
        machine.asking.store(false, Ordering::SeqCst);
        Ok(now)
    })
    .await?
}

/// Puts the machine and the four calls into a window's program. The
/// program and its tests both build it here. A window that is closed
/// stops its miner before it goes.
fn wired<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    machine: Arc<Machine>,
) -> tauri::Builder<R> {
    builder
        .manage(machine)
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                window.state::<Arc<Machine>>().runner.stop();
            }
        })
        .invoke_handler(tauri::generate_handler![
            window_settings,
            start_miner,
            stop_miner,
            miner_now,
        ])
}

fn main() {
    let passed_on: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let getenv = |name: &str| {
        std::env::var_os(name)
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    // Which network, and so which ports the node on this machine answers
    // on, is the node's own code. A network that is not one is told on
    // the screen, where a person can read it, and nothing is started.
    let asked_for = requested_network_name(&passed_on, &getenv);
    let (chosen, problem) = match select_network(&asked_for, &getenv) {
        Ok(chosen) => (chosen, None),
        Err(why) => (
            select_network("", &|_| String::new()).expect("the network the program runs on"),
            Some(format!(
                "This window was started for a network it does not know: {why}"
            )),
        ),
    };
    let beside = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let machine = Arc::new(Machine {
        runner: Runner::default(),
        ask: Arc::new(OverHttp),
        ports: Ports {
            status: chosen.places.status_port,
            pages: chosen.net.sync_port,
        },
        network: chosen.network.name.clone(),
        problem,
        passed_on,
        beside,
        started_in: std::env::current_dir().unwrap_or_default(),
        cores: std::thread::available_parallelism().map_or(1, usize::from),
        asking: AtomicBool::new(false),
    });
    if let Err(why) = wired(tauri::Builder::default(), machine).run(tauri::generate_context!()) {
        eprintln!("The miner's window could not be opened: {why}");
        std::process::exit(1);
    }
}
