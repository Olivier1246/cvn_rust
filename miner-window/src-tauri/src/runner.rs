//! Starting `cvn_miner`, hearing what it says, and stopping it.
//!
//! Nothing here knows of a window, and nothing here knows a rule of the
//! chain: the miner is the tested program, run as it is run from a
//! terminal, with its options on the command line.
//!
//! Two things are promised of stopping it. The miner is asked to end
//! first, as Ctrl-C asks it in a terminal, so that it does what it has
//! left to do. And nothing it started is left behind, whether it ended
//! when asked or not, and whether this program ended as it should or not:
//! on Windows the miner and everything it starts (the fast miner) are held
//! in one job, which the system ends when this program lets go of it.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cvn_core::address::looks_like_address;

/// How many of the miner's lines are kept for the screen.
pub const LINES_KEPT: usize = 400;
/// How long the miner is given to end once it is asked to.
pub const TIME_TO_END: Duration = Duration::from_secs(8);
/// The most threads a person may ask for: more than any machine this is
/// run on has, and small enough to be a figure someone meant.
pub const MOST_THREADS: u32 = 1024;

/// The miner's file name on this system.
pub fn program_name() -> &'static str {
    if cfg!(windows) {
        "cvn_miner.exe"
    } else {
        "cvn_miner"
    }
}

/// Where the miner is: beside this program, as a release package holds
/// the two, then in the folder this program was started in, then where a
/// build from the source leaves it under that folder.
pub fn find_miner(beside: &Path, started_in: &Path) -> Option<PathBuf> {
    [
        beside.join(program_name()),
        started_in.join(program_name()),
        started_in
            .join("target")
            .join("release")
            .join(program_name()),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

/// The options the miner is started with to mine alone: what this
/// program was itself started with (a network, for one), then the address
/// to mine to and, where one was asked for, the number of threads.
///
/// An address that is not one is refused here, in the window's own words,
/// before any program is started: the miner would refuse it too.
pub fn command_line(
    passed_on: &[String],
    address: &str,
    threads: u32,
) -> Result<Vec<String>, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("Give the CVN address to mine to. The wallet makes one.".to_string());
    }
    if !looks_like_address(address) {
        return Err(format!(
            "{address} is not a CVN address. Nobody holds a key for it, so coins mined to it could never be spent."
        ));
    }
    if threads > MOST_THREADS {
        return Err(format!("{threads} threads is more than a machine has."));
    }
    for taken in ["--miner-address", "--threads"] {
        if passed_on.iter().any(|arg| arg == taken) {
            return Err(format!(
                "This window was started with {taken}, which it sets itself. Start it without."
            ));
        }
    }
    let mut args = passed_on.to_vec();
    args.extend(["--miner-address".to_string(), address.to_string()]);
    if threads > 0 {
        args.extend(["--threads".to_string(), threads.to_string()]);
    }
    Ok(args)
}

/// A line as it is shown: without the codes a terminal reads as colours.
pub fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut letters = line.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter == '\u{1b}' && letters.peek() == Some(&'[') {
            letters.next();
            // The code runs to its first letter.
            for inside in letters.by_ref() {
                if inside.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        if letter != '\r' {
            out.push(letter);
        }
    }
    out
}

/// The miner's last lines, each with its number counted from the first
/// line ever said, so that the screen can ask for those it has not had.
#[derive(Debug, Default)]
pub struct Lines {
    /// The number of the next line to come.
    next: u64,
    kept: VecDeque<String>,
}

impl Lines {
    pub fn push(&mut self, line: String) {
        if self.kept.len() == LINES_KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back(line);
        self.next += 1;
    }

    /// The lines numbered `after` and later that are still kept, and the
    /// number to ask with next time.
    pub fn after(&self, after: u64) -> (u64, Vec<String>) {
        let first_kept = self.next - self.kept.len() as u64;
        let skip = usize::try_from(after.saturating_sub(first_kept)).unwrap_or(usize::MAX);
        (self.next, self.kept.iter().skip(skip).cloned().collect())
    }
}

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A miner that was started, and the job it is held in.
struct Started {
    child: Child,
    job: job::Job,
}

/// The one miner this window runs.
#[derive(Default)]
pub struct Runner {
    started: Mutex<Option<Started>>,
    lines: Arc<Mutex<Lines>>,
}

impl Runner {
    /// Says a line of the window's own among the miner's.
    pub fn say(&self, line: &str) {
        locked(&self.lines).push(line.to_string());
    }

    /// Starts the miner in `folder`, where its chain and its settings are.
    /// One that this window started and that still runs is not started
    /// beside.
    pub fn start(&self, program: &Path, folder: &Path, args: &[String]) -> Result<(), String> {
        let mut started = locked(&self.started);
        if let Some(running) = started.as_mut()
            && matches!(running.child.try_wait(), Ok(None))
        {
            return Err("The miner is running already.".to_string());
        }
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(folder)
            // Nobody types to it: what it would ask, it is told on its
            // command line, and a question it still asks ends at once.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        job::before_start(&mut command);
        let mut child = command
            .spawn()
            .map_err(|why| format!("{} could not be started: {why}", program.display()))?;
        let job = job::Job::holding(&child);
        for said in [
            child
                .stdout
                .take()
                .map(|out| Box::new(out) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|out| Box::new(out) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let lines = Arc::clone(&self.lines);
            std::thread::spawn(move || {
                // A line that is not UTF-8 is shown as far as it can be.
                for line in BufReader::new(said).split(b'\n').map_while(Result::ok) {
                    let line = plain(&String::from_utf8_lossy(&line));
                    if !line.trim().is_empty() {
                        locked(&lines).push(line);
                    }
                }
            });
        }
        *started = Some(Started { child, job });
        Ok(())
    }

    /// Whether the miner this window started is running. One that has
    /// ended by itself is said to have, once, with how it ended.
    pub fn running(&self) -> bool {
        let mut started = locked(&self.started);
        let Some(running) = started.as_mut() else {
            return false;
        };
        match running.child.try_wait() {
            Ok(None) => true,
            ended => {
                let how = match ended {
                    Ok(Some(status)) => status.to_string(),
                    _ => "it could not be asked how".to_string(),
                };
                *started = None;
                drop(started);
                self.say(&format!("The miner ended by itself ({how})."));
                false
            }
        }
    }

    /// Stops the miner this window started, and everything it started.
    /// Says whether there was one to stop.
    pub fn stop(&self) -> bool {
        let Some(mut running) = locked(&self.started).take() else {
            return false;
        };
        if matches!(running.child.try_wait(), Ok(None)) && job::ask_to_end(&running.child) {
            let asked = Instant::now();
            while asked.elapsed() < TIME_TO_END && matches!(running.child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // Whatever is left: the miner if it did not end, and anything it
        // started that did not end with it.
        running.job.end();
        let _ = running.child.kill();
        let _ = running.child.wait();
        self.say("The miner was stopped.");
        true
    }

    /// The miner's lines numbered `after` and later, and the number to ask
    /// with next time.
    pub fn lines_after(&self, after: u64) -> (u64, Vec<String>) {
        locked(&self.lines).after(after)
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod job {
    //! A job of the system's that holds the miner and what it starts.

    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Console::{
        AttachConsole, CTRL_BREAK_EVENT, FreeConsole, GenerateConsoleCtrlEvent,
        SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

    /// The miner has a console of its own that is not shown, so that no
    /// black window opens beside this one, and is the first of a group of
    /// its own, so that it can be asked to end without this program being
    /// asked too.
    pub fn before_start(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }

    pub struct Job(HANDLE);

    // The handle is the system's name for the job, good on any thread.
    unsafe impl Send for Job {}

    impl Job {
        /// A job that ends everything in it when it is let go of, with
        /// the miner put in it. What the miner starts afterwards is in it
        /// too. Where the system gives no job, the miner still runs, and
        /// is ended alone.
        pub fn holding(child: &Child) -> Job {
            // SAFETY: every pointer handed over is to a value that lives
            // through its call, and the handles are the system's own.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Job(job);
                }
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE);
                Job(job)
            }
        }

        /// Ends everything in the job now.
        pub fn end(&self) {
            if !self.0.is_null() {
                // SAFETY: the handle is this job's, open until it is dropped.
                unsafe { TerminateJobObject(self.0, 1) };
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the handle is this job's, and is closed once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// This program passes over what it sends the miner's console.
    unsafe extern "system" fn passed_over(_what: u32) -> i32 {
        1
    }

    /// Asks the miner to end, as Ctrl-Break asks a program in a terminal:
    /// the miner does what it has left to do and ends. Says whether it
    /// was asked. It cannot be while this program has a console of its
    /// own, as it has when it is run from a terminal to be tried: then
    /// the miner is ended without being asked.
    pub fn ask_to_end(child: &Child) -> bool {
        // SAFETY: the calls take plain numbers and a function that lives
        // as long as the program.
        unsafe {
            if AttachConsole(child.id()) == 0 {
                return false;
            }
            SetConsoleCtrlHandler(Some(passed_over), 1);
            let asked = GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) != 0;
            FreeConsole();
            SetConsoleCtrlHandler(Some(passed_over), 0);
            asked
        }
    }
}

#[cfg(not(windows))]
mod job {
    //! Where the system has no jobs: the miner is ended alone. The window
    //! is built for Windows first; the other systems' turn comes with
    //! their package.

    use std::process::{Child, Command};

    pub fn before_start(_command: &mut Command) {}

    pub struct Job;

    impl Job {
        pub fn holding(_child: &Child) -> Job {
            Job
        }

        pub fn end(&self) {}
    }

    pub fn ask_to_end(_child: &Child) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: &str = "CVN_9444629fa0d3dcbb27dbbcbbebfd91f626984ca86cd1fbf0";

    #[test]
    fn the_miner_is_started_with_the_address_and_the_threads_asked_for() {
        let passed_on = vec!["--network".to_string(), "cvn_testnet".to_string()];
        assert_eq!(
            command_line(&passed_on, &format!("  {ADDRESS} "), 0).unwrap(),
            ["--network", "cvn_testnet", "--miner-address", ADDRESS]
        );
        assert_eq!(
            command_line(&[], ADDRESS, 6).unwrap(),
            ["--miner-address", ADDRESS, "--threads", "6"]
        );
    }

    #[test]
    fn an_address_that_is_none_is_refused_before_anything_is_started() {
        let nothing = command_line(&[], "  ", 0).unwrap_err();
        assert!(nothing.contains("Give the CVN address"), "{nothing}");
        // One letter of a real address changed: its check no longer holds.
        let mistyped = ADDRESS.replace("9444", "9445");
        let refused = command_line(&[], &mistyped, 0).unwrap_err();
        assert!(refused.contains("is not a CVN address"), "{refused}");
        let too_many = command_line(&[], ADDRESS, MOST_THREADS + 1).unwrap_err();
        assert!(too_many.contains("more than a machine has"), "{too_many}");
        // What the window sets is not also taken from its own start.
        let twice = command_line(&["--threads".to_string(), "2".to_string()], ADDRESS, 0);
        assert!(twice.unwrap_err().contains("--threads"));
    }

    #[test]
    fn a_line_is_shown_without_a_terminals_colour_codes() {
        assert_eq!(
            plain("\u{1b}[92m [SUCCESS] Block #7\u{1b}[0m\r"),
            " [SUCCESS] Block #7"
        );
        assert_eq!(plain("no codes"), "no codes");
        // A code that never ends takes the rest of the line with it.
        assert_eq!(plain("kept\u{1b}[38;5"), "kept");
    }

    #[test]
    fn the_screen_is_given_the_lines_it_has_not_had() {
        let mut lines = Lines::default();
        assert_eq!(lines.after(0), (0, vec![]));
        for number in 0..3 {
            lines.push(format!("line {number}"));
        }
        assert_eq!(
            lines.after(0),
            (3, vec!["line 0".into(), "line 1".into(), "line 2".into()])
        );
        assert_eq!(lines.after(2), (3, vec!["line 2".to_string()]));
        assert_eq!(lines.after(3), (3, vec![]));
        // Asked with a number past the end, as after this program began
        // anew: nothing, and the number to ask with.
        assert_eq!(lines.after(99), (3, vec![]));
        // More lines than are kept: the oldest go, the numbers go on.
        for number in 3..(LINES_KEPT as u64 + 10) {
            lines.push(format!("line {number}"));
        }
        let (next, kept) = lines.after(0);
        assert_eq!(next, LINES_KEPT as u64 + 10);
        assert_eq!(kept.len(), LINES_KEPT);
        assert_eq!(kept[0], "line 10");
    }

    #[test]
    fn the_miner_is_looked_for_beside_the_window_first() {
        let beside = tempfile::tempdir().unwrap();
        let started_in = tempfile::tempdir().unwrap();
        assert_eq!(find_miner(beside.path(), started_in.path()), None);
        let built = started_in.path().join("target").join("release");
        std::fs::create_dir_all(&built).unwrap();
        std::fs::write(built.join(program_name()), b"").unwrap();
        assert_eq!(
            find_miner(beside.path(), started_in.path()),
            Some(built.join(program_name()))
        );
        std::fs::write(beside.path().join(program_name()), b"").unwrap();
        assert_eq!(
            find_miner(beside.path(), started_in.path()),
            Some(beside.path().join(program_name()))
        );
    }

    /// Waits for something to be so, for as long as a slow machine needs.
    #[cfg(windows)]
    fn until(what: &str, mut so: impl FnMut() -> bool) {
        let began = Instant::now();
        while !so() {
            assert!(began.elapsed() < Duration::from_secs(30), "never: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether a process with this number is running.
    #[cfg(windows)]
    fn is_running(pid: &str) -> bool {
        let listed = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("tasklist");
        String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{pid}\""))
    }

    /// The stand-in for the miner is the system's own command program,
    /// which says two lines and then starts a program of its own that
    /// would run for minutes: as the miner starts the fast miner.
    #[cfg(windows)]
    #[test]
    fn a_started_program_is_heard_and_stopped_with_everything_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let runner = Runner::default();
        let args: Vec<String> = [
            "/C",
            "echo first line& echo second line 1>&2& ping -n 300 127.0.0.1 >nul",
        ]
        .map(str::to_string)
        .into();
        let program = PathBuf::from(std::env::var("ComSpec").unwrap_or("cmd.exe".to_string()));
        runner.start(&program, folder.path(), &args).unwrap();
        assert!(runner.running());
        // One at a time.
        let beside = runner.start(&program, folder.path(), &args).unwrap_err();
        assert_eq!(beside, "The miner is running already.");
        // What it says is heard, from both of the places it says things.
        until("both lines", || runner.lines_after(0).1.len() == 2);
        let mut heard = runner.lines_after(0).1;
        heard.sort();
        assert_eq!(heard, ["first line", "second line "]);

        // The program it started, found by asking the system whose it is.
        let ours = locked(&runner.started).as_ref().unwrap().child.id();
        let mut started_by_it = String::new();
        until("the program it started", || {
            let asked = Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!(
                        "(Get-CimInstance Win32_Process -Filter \"ParentProcessId={ours} AND Name='PING.EXE'\").ProcessId"
                    ),
                ])
                .output()
                .expect("powershell");
            started_by_it = String::from_utf8_lossy(&asked.stdout).trim().to_string();
            !started_by_it.is_empty()
        });
        assert!(is_running(&started_by_it), "{started_by_it} runs");

        assert!(runner.stop());
        assert!(!runner.running());
        until("the program it started to be gone", || {
            !is_running(&started_by_it)
        });
        assert!(!is_running(&ours.to_string()));
        assert_eq!(
            runner.lines_after(2).1,
            ["The miner was stopped."],
            "the window says so among the lines"
        );
        // Nothing left to stop.
        assert!(!runner.stop());
    }

    #[cfg(windows)]
    #[test]
    fn a_program_that_ends_by_itself_is_said_to_have_ended() {
        let folder = tempfile::tempdir().unwrap();
        let runner = Runner::default();
        let program = PathBuf::from(std::env::var("ComSpec").unwrap_or("cmd.exe".to_string()));
        let args: Vec<String> = ["/C", "echo refused& exit 3"].map(str::to_string).into();
        runner.start(&program, folder.path(), &args).unwrap();
        until("it to end", || !runner.running());
        until("its line", || runner.lines_after(0).1.len() == 2);
        let mut heard = runner.lines_after(0).1;
        heard.sort();
        assert_eq!(heard[1], "refused");
        assert!(
            heard[0].starts_with("The miner ended by itself (") && heard[0].contains('3'),
            "{heard:?}"
        );
        // It can be started again.
        runner.start(&program, folder.path(), &args).unwrap();
    }

    #[test]
    fn a_program_that_is_not_there_is_said_not_to_start() {
        let folder = tempfile::tempdir().unwrap();
        let runner = Runner::default();
        let missing = folder.path().join(program_name());
        let why = runner.start(&missing, folder.path(), &[]).unwrap_err();
        assert!(why.contains("could not be started"), "{why}");
        assert!(!runner.running());
    }
}
