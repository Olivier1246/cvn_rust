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
//! These are the first two steps of the mining app (planned 29 December
//! 2026), on Windows: mining alone, and mining at a pool with the choice
//! between the built-in miner and the fast one. A trusted node and a pool
//! of one's own come after them.

// A program with a window opens no terminal beside it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod figures;
mod runner;
#[cfg(test)]
mod wiring;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cvn_node::start::chosen::{fast_miner_unpacked, requested_network_name};
use cvn_node::start::places::select_network;
use serde_json::{Value, json};
use tauri::{Manager, State};

use figures::{Ask, OverHttp, Ports, figures};
use runner::{Asked, Runner, command_line, find_miner, program_name};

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
    /// The pool this window's miner was last started at, or nothing if it
    /// was started to mine alone.
    pub at_pool: Mutex<String>,
}

/// What was last asked for here: the window's own settings first, and
/// with none of them the address the miner's settings hold.
pub fn saved(folder: &Path) -> Asked {
    let read = |name: &str| -> Option<Value> {
        serde_json::from_slice(&std::fs::read(folder.join(name)).ok()?).ok()
    };
    if let Some(own) = read(SETTINGS_FILE) {
        let text = |name: &str| own[name].as_str().unwrap_or("").to_string();
        let threads = own["threads"]
            .as_u64()
            .and_then(|threads| u32::try_from(threads).ok());
        return Asked {
            address: text("address"),
            threads: threads.unwrap_or(0),
            pool: text("pool"),
            miner: text("miner"),
            fast_miner_path: text("fast_miner_path"),
        };
    }
    let miners = read(MINERS_SETTINGS_FILE);
    let address = miners
        .as_ref()
        .and_then(|miners| miners["miner_address"].as_str())
        .unwrap_or("");
    Asked {
        address: address.to_string(),
        ..Asked::default()
    }
}

impl Machine {
    /// What the screen shows before anything is started.
    pub fn settings(&self) -> Value {
        let saved = saved(&self.started_in);
        let miner = find_miner(&self.beside, &self.started_in);
        // The fast miner is looked for where the miner itself looks: in
        // `xmrig-cvn` in the folder the miner's own file is in.
        let fast_miner_found = fast_miner_unpacked(miner.as_deref().and_then(Path::parent));
        json!({
            "address": saved.address,
            "threads": saved.threads,
            "pool": saved.pool,
            "miner": saved.miner,
            "fast_miner_path": saved.fast_miner_path,
            "fast_miner_found": fast_miner_found,
            "cores": self.cores,
            "network": self.network,
            "problem": self.problem,
            "miner_found": miner.is_some(),
            "miner_name": program_name(),
        })
    }

    /// Starts the miner to mine to an address: alone, or at the pool
    /// asked for.
    pub fn start(&self, asked: &Asked) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        let args = command_line(&self.passed_on, asked)?;
        let place = asked.fast_miner_path.trim();
        if !place.is_empty() && asked.miner.trim() != "builtin" && !Path::new(place).is_file() {
            return Err(format!(
                "There is no file at {place}. Give the whole path of the fast miner's own file, or leave the field empty to have it looked for in the folder xmrig-cvn."
            ));
        }
        let program = find_miner(&self.beside, &self.started_in).ok_or_else(|| {
            format!(
                "{} was not found beside this program. Keep the two in one folder, as the release package holds them.",
                program_name()
            )
        })?;
        // A node that answers here and is not this window's is someone's
        // running miner: a second one in the same folder would be refused
        // the chain file, and one elsewhere the ports. One started to mine
        // at a pool beside it would take the machine's work from it.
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
        *self.at_pool.lock().unwrap_or_else(PoisonError::into_inner) =
            asked.pool.trim().to_string();
        // What was typed is kept only once it has started a miner.
        let kept = json!({
            "address": asked.address.trim(),
            "threads": asked.threads,
            "pool": asked.pool.trim(),
            "miner": asked.miner.trim(),
            "fast_miner_path": asked.fast_miner_path.trim(),
        });
        let _ = std::fs::write(self.started_in.join(SETTINGS_FILE), format!("{kept:#}\n"));
        Ok(())
    }

    /// How things stand now: whether this window's miner runs, the node's
    /// figures, and the miner's lines numbered `after` and later.
    pub fn now(&self, address: &str, after: u64) -> Value {
        let mut now = figures(&*self.ask, &self.ports, address);
        let (next, lines) = self.runner.lines_after(after);
        let running = self.runner.running();
        // At a pool the miner runs no node: the screen is told the pool,
        // and has the miner's own lines for the rest.
        let pool = if running {
            self.at_pool
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        } else {
            String::new()
        };
        now["running"] = json!(running);
        now["pool"] = json!(pool);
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
    pool: String,
    miner: String,
    fast_miner_path: String,
) -> Result<(), String> {
    let asked = Asked {
        address,
        threads,
        pool,
        miner,
        fast_miner_path,
    };
    answered(&machine, move |machine| machine.start(&asked)).await?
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
        at_pool: Mutex::default(),
    });
    if let Err(why) = wired(tauri::Builder::default(), machine).run(tauri::generate_context!()) {
        eprintln!("The miner's window could not be opened: {why}");
        std::process::exit(1);
    }
}
