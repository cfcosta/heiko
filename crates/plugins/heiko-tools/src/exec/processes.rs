//! The processes a run started and left running (`exec_command`), kept
//! between its tool calls and turns, as Codex keeps its background
//! terminals (`unified_exec`).
//!
//! A process runs under a pseudo-terminal. A task reads its events as
//! they come and keeps what it wrote until a call reads it, so output
//! is not lost between polls. [`Processes`] keeps up to [`MAX_PROCESSES`]
//! of them by id; past that, the least recently used goes, one that
//! exited first, and the newest few stay. A process whose end a call
//! reported leaves. Dropping the store, or a process, kills its process
//! group.

use std::{
    collections::HashMap,
    io::Write as _,
    path::PathBuf,
    sync::{
        Arc,
        Mutex,
        MutexGuard,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
    },
    time::Instant,
};

use heiko_terminal::Size;
use heiko_terminal_pty::{Command, Event, Input, Killer};
use tokio::sync::watch;

use super::clean::{Cleaner, Taken};

/// The most processes kept at once.
pub const MAX_PROCESSES: usize = 64;

/// How many of the most recently used are never pruned.
const PROTECTED: usize = 8;

/// The most raw output kept for the terminal view of one call, in bytes:
/// the newest.
pub const MAX_RAW: usize = 4 << 20;

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    /// Its exit code (128 + N for signal N).
    pub code: i32,
}

/// What a process wrote, and whether it is done.
#[derive(Debug)]
pub struct Shared {
    state: Mutex<State>,
    /// Bumped whenever the state changes.
    changed: watch::Sender<u64>,
}

#[derive(Debug)]
struct State {
    cleaner: Cleaner,
    /// The raw bytes not handed to a call yet.
    raw: Vec<u8>,
    /// Raw bytes lost to [`MAX_RAW`].
    raw_lost: bool,
    exit: Option<Exit>,
    /// Every byte it wrote, counted.
    output_bytes: u64,
    last_used: Instant,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cleaner: Cleaner::default(),
            raw: Vec::new(),
            raw_lost: false,
            exit: None,
            output_bytes: 0,
            last_used: Instant::now(),
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("not poisoned")
    }

    fn touch(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

/// What a call read from a process.
#[derive(Debug, Default)]
pub struct Read {
    pub text: Taken,
    /// The raw output since the last read.
    pub raw: Vec<u8>,
    pub raw_lost: bool,
    pub exit: Option<Exit>,
    pub output_bytes: u64,
}

/// One process, as the store holds it. Dropping it kills the process
/// group.
pub struct Process {
    pub id: i32,
    pub command: String,
    pub size: Size,
    pub started: Instant,
    pub confined: bool,
    shared: Arc<Shared>,
    killer: Killer,
    input: Option<Input>,
    /// Whether its end was handed over: to a call that reported it, or
    /// to the notice that wakes the model. Shared with its watcher
    /// ([`Self::watch_end`]), which outlives it.
    end_taken: Arc<AtomicBool>,
    /// One call at a time reads or writes it.
    pub(super) turn: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Process {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Process")
            .field("id", &self.id)
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.shared.state().exit.is_none() {
            self.killer.kill();
        }
    }
}

impl Process {
    /// Whether it reads input: it started on a terminal of its own
    /// (`tty`).
    pub fn has_input(&self) -> bool {
        self.input.is_some()
    }

    /// Writes `chars` to its terminal.
    pub async fn write(&self, chars: &str) -> std::io::Result<()> {
        match &self.input {
            Some(input) => input.write(chars.as_bytes()).await,
            None => Err(std::io::Error::other("no input")),
        }
    }

    /// Takes the right to tell of its end: true once, for whoever asks
    /// first.
    pub fn take_end(&self) -> bool {
        !self.end_taken.swap(true, Ordering::SeqCst)
    }

    /// Calls `notify` once as the process ends: with `false` when no call
    /// reported the end first, which it takes, else with `true`, though
    /// the store let go of it once reported. A process the store let go
    /// of unreported, or killed, is not told of.
    pub fn watch_end(
        self: &Arc<Self>,
        processes: &Processes,
        notify: impl FnOnce(Exit, bool) + Send + 'static,
    ) {
        let weak = Arc::downgrade(self);
        // Its state and whether its end was taken outlive it: a call
        // that reports the end lets it go.
        let (shared, taken) = (self.shared.clone(), self.end_taken.clone());
        let mut changes = self.changes();
        let weak_processes = Arc::downgrade(&processes.0);
        tokio::spawn(async move {
            loop {
                let exit = shared.state().exit;
                if let Some(exit) = exit {
                    // Not held across a wait for output: the store may
                    // let it go.
                    let process = weak.upgrade();
                    // A call reading it now reports the end itself.
                    if let Some(process) = &process {
                        drop(process.turn.lock().await);
                    }
                    let kept = process.as_ref().is_some_and(|process| {
                        weak_processes
                            .upgrade()
                            .map(Processes)
                            .and_then(|processes| processes.get(process.id))
                            .is_some_and(|kept| Arc::ptr_eq(&kept, process))
                    });
                    if kept && !taken.swap(true, Ordering::SeqCst) {
                        notify(exit, false);
                    } else if taken.load(Ordering::SeqCst) {
                        notify(exit, true);
                    }
                    return;
                }
                if changes.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    pub fn has_exited(&self) -> bool {
        self.shared.state().exit.is_some()
    }

    /// A receiver that wakes when the process writes or ends.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.changed.subscribe()
    }

    /// Everything unread, handed over.
    pub fn read(&self) -> Read {
        let mut state = self.shared.state();
        Self::take_read(&mut state)
    }

    /// Everything unread if anything waits or the process ended, under a
    /// single state lock.
    pub fn try_read(&self) -> Option<Read> {
        let mut state = self.shared.state();
        let ready = state.exit.is_some()
            || !state.raw.is_empty()
            || state.cleaner.has_unread();
        ready.then(|| Self::take_read(&mut state))
    }

    fn take_read(state: &mut State) -> Read {
        state.last_used = Instant::now();
        Read {
            text: state.cleaner.take(),
            raw: std::mem::take(&mut state.raw),
            raw_lost: std::mem::take(&mut state.raw_lost),
            exit: state.exit,
            output_bytes: state.output_bytes,
        }
    }

    /// Whether anything unread waits, or the process ended.
    pub fn ready(&self) -> bool {
        let state = self.shared.state();
        state.exit.is_some()
            || !state.raw.is_empty()
            || state.cleaner.has_unread()
    }

    /// Gives back what a call read but could not report, so the next one
    /// does.
    pub fn unread(&self, read: Read) {
        let mut state = self.shared.state();
        let mut raw = read.raw;
        raw.append(&mut state.raw);
        state.raw = raw;
        state.cleaner.give_back(read.text.text);
    }
}

/// A run's processes. Clones share them.
#[derive(Clone, Default)]
pub struct Processes(Arc<Inner>);

/// Private directory holding full-output spill files for a [`Processes`]
/// store. Removed when the store is cleared or dropped.
struct SpillDir(PathBuf);

impl Drop for SpillDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_spill_dir() -> std::io::Result<SpillDir> {
    use std::os::unix::fs::DirBuilderExt as _;
    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..256 {
        let seq = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let candidate =
            base.join(format!("heiko-exec-{pid}-{nanos:08x}-{seq}"));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&candidate) {
            Ok(()) => return Ok(SpillDir(candidate)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique spill directory",
    ))
}

#[derive(Default)]
struct Inner {
    processes: Mutex<HashMap<i32, Arc<Process>>>,
    next: AtomicI32,
    spills: Mutex<Option<SpillDir>>,
    next_spill: AtomicU64,
}

impl std::fmt::Debug for Processes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Processes").finish_non_exhaustive()
    }
}

impl Processes {
    pub fn new() -> Self {
        Self::default()
    }

    /// The process `id`, if the store has it.
    pub fn get(&self, id: i32) -> Option<Arc<Process>> {
        self.0
            .processes
            .lock()
            .expect("not poisoned")
            .get(&id)
            .cloned()
    }

    /// How many it holds.
    pub fn len(&self) -> usize {
        self.0.processes.lock().expect("not poisoned").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops `id`, and kills it if it still runs.
    pub fn remove(&self, id: i32) {
        let removed =
            self.0.processes.lock().expect("not poisoned").remove(&id);
        drop(removed);
    }

    /// Kills every process, clears spilled output files, and forgets them.
    pub fn terminate_all(&self) {
        let old = std::mem::take(
            &mut *self.0.processes.lock().expect("not poisoned"),
        );
        let spills = self.0.spills.lock().expect("not poisoned").take();
        drop(old);
        drop(spills);
    }

    /// Writes `text` to a `0o600` file in this store's private spill
    /// directory off the async runtime, returning its path if written.
    pub async fn spill(
        &self,
        process_id: i32,
        text: String,
    ) -> Option<PathBuf> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let inner = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let dir = {
                let mut guard = inner.spills.lock().expect("not poisoned");
                if guard.is_none() {
                    *guard = Some(create_spill_dir().ok()?);
                }
                guard.as_ref()?.0.clone()
            };
            let seq = inner.next_spill.fetch_add(1, Ordering::Relaxed) + 1;
            let path = dir.join(format!("output-{process_id}-{seq}.log"));
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .ok()?;
            if file.write_all(text.as_bytes()).is_err() {
                let _ = std::fs::remove_file(&path);
                return None;
            }
            Some(path)
        })
        .await
        .ok()
        .flatten()
    }

    /// Starts `command` and keeps it under a new id.
    pub fn start(
        &self,
        command: Command,
        text: String,
        confined: bool,
    ) -> std::io::Result<Arc<Process>> {
        let size = Size::TOOL;
        let mut run = command.size(size).spawn()?;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: watch::Sender::new(0),
        });
        let process = Arc::new(Process {
            id: self.0.next.fetch_add(1, Ordering::SeqCst) + 1,
            command: text,
            size,
            started: Instant::now(),
            confined,
            shared: shared.clone(),
            killer: run.killer(),
            input: run.input(),
            end_taken: Arc::default(),
            turn: tokio::sync::Mutex::new(()),
        });
        tokio::spawn(async move {
            while let Some(event) = run.next().await {
                match event {
                    Event::Output(bytes) => {
                        let mut state = shared.state();
                        state.cleaner.feed(&bytes);
                        state.output_bytes += bytes.len() as u64;
                        state.raw.extend_from_slice(&bytes);
                        if state.raw.len() > MAX_RAW {
                            let cut = state.raw.len() - MAX_RAW;
                            state.raw.drain(..cut);
                            state.raw_lost = true;
                        }
                    }
                    Event::Exit(end) => {
                        let code = end
                            .ok()
                            .and_then(|finished| finished.status)
                            .map_or(1, super::exit_code_of);
                        shared.state().exit = Some(Exit { code });
                    }
                    Event::Text(_) | Event::Screen(_) => continue,
                }
                shared.touch();
            }
            // The stream ended without an exit: the process is gone.
            let mut state = shared.state();
            if state.exit.is_none() {
                state.exit = Some(Exit { code: 1 });
            }
            drop(state);
            shared.touch();
        });
        let pruned = {
            let mut processes = self.0.processes.lock().expect("not poisoned");
            let pruned = prune(&mut processes);
            processes.insert(process.id, process.clone());
            pruned
        };
        // Killed outside the lock.
        drop(pruned);
        Ok(process)
    }
}

/// Removes the process to make room for one more, when the store is
/// full: the least recently used that is not among the newest
/// [`PROTECTED`], one that exited first.
fn prune(processes: &mut HashMap<i32, Arc<Process>>) -> Option<Arc<Process>> {
    if processes.len() < MAX_PROCESSES {
        return None;
    }
    let mut by_use: Vec<(i32, Instant, bool)> = processes
        .values()
        .map(|p| {
            let state = p.shared.state();
            (p.id, state.last_used, state.exit.is_some())
        })
        .collect();
    by_use.sort_by_key(|(_, used, _)| *used);
    let candidates = &by_use[..by_use.len().saturating_sub(PROTECTED)];
    let pick = candidates
        .iter()
        .find(|(_, _, exited)| *exited)
        .or(candidates.first())
        .map(|(id, _, _)| *id)?;
    processes.remove(&pick)
}
