//! [`Command`]: run a program under a pseudo-terminal and stream what it
//! writes.
//!
//! The program gets a real terminal of a fixed size on stdout and
//! stderr, so it prints colors and progress bars, and stdin on
//! `/dev/null`, so nothing waits for input. [`Command::interactive`]
//! puts stdin on the terminal too, and [`Run::input`] writes to it. It
//! leads its own session and process group with the terminal as its
//! controlling terminal.

use std::{
    ffi::OsString,
    io,
    os::fd::{BorrowedFd, OwnedFd},
    path::PathBuf,
    process::{ExitStatus, Stdio},
    sync::Arc,
    time::Duration,
};

use rustix::{
    fs::{Mode, OFlags},
    process::{Pid, Signal},
    pty::OpenptFlags,
    termios::Winsize,
};
use tokio::io::{Interest, unix::AsyncFd};

/// Opens a PTY master fd with `O_RDWR | O_NOCTTY` and ensures `FD_CLOEXEC` is
/// set. `OpenptFlags::CLOEXEC` is only exposed by `rustix` on Linux, FreeBSD,
/// and NetBSD; on macOS/Darwin and other POSIX targets, set `FD_CLOEXEC` via
/// `fcntl` right after `posix_openpt`.
fn open_pty_master() -> io::Result<OwnedFd> {
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
    ))]
    {
        rustix::pty::openpt(
            OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC,
        )
        .map_err(io::Error::from)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
    )))]
    {
        let master =
            rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)
                .map_err(io::Error::from)?;
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)
            .map_err(io::Error::from)?;
        Ok(master)
    }
}

/// How long the terminal must be idle, after the process has exited,
/// before the run ends: a grandchild still holding the terminal would
/// otherwise lose what it writes last.
pub const DEFAULT_IDLE: Duration = Duration::from_millis(100);

/// The environment every run gets, before [`Command::env`]: a terminal
/// type every system knows, and pagers that never wait for a key.
const ENV: [(&str, &str); 5] = [
    ("TERM", "xterm-256color"),
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("MANPAGER", "cat"),
    ("LESS", "-FRX"),
];

/// How many bytes one read of the terminal takes, at most.
const READ_BUFFER: usize = 8192;

/// Kills a run's process group. Cloneable and `Send`, so a timeout or a
/// cancel can use it from anywhere.
#[derive(Debug, Clone)]
pub struct Killer {
    pgid: Pid,
}

impl Killer {
    /// Sends `SIGKILL` to the whole process group. The run still ends
    /// through [`Event::Exit`], after the last output is read.
    pub fn kill(&self) {
        let _ = rustix::process::kill_process_group(self.pgid, Signal::KILL);
    }
}

/// A program to run under a pseudo-terminal. Needs a tokio runtime with
/// I/O enabled.
#[derive(Debug, Clone)]
pub struct Command {
    program: OsString,
    args: Vec<OsString>,
    launcher: Vec<OsString>,
    cwd: Option<PathBuf>,
    env: Vec<(OsString, OsString)>,
    idle: Duration,
    interactive: bool,
}

impl Command {
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            launcher: Vec::new(),
            cwd: None,
            env: Vec::new(),
            idle: DEFAULT_IDLE,
            interactive: false,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Starts the program through `launcher`: the process is
    /// `launcher… program args…`, as `env -i` or `direnv exec <dir>`
    /// would run it. Empty starts the program itself.
    pub fn through<I, S>(mut self, launcher: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.launcher = launcher.into_iter().map(Into::into).collect();
        self
    }

    pub fn current_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    /// Sets a variable, over the defaults (`TERM=xterm-256color`, and
    /// `cat` as every pager).
    pub fn env(
        mut self,
        key: impl Into<OsString>,
        value: impl Into<OsString>,
    ) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// How long output must stop, after the process exits, before the
    /// run ends; [`DEFAULT_IDLE`] by default.
    pub fn idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    /// Puts the program's stdin on the terminal, for [`Run::input`] to
    /// write to: a line, or a control character such as `^C` (which the
    /// terminal turns into `SIGINT`) or `^D` (end of input). Off by
    /// default: stdin is `/dev/null`, and a program that reads
    /// `/dev/tty` gets end of file at once.
    pub fn interactive(mut self, on: bool) -> Self {
        self.interactive = on;
        self
    }

    /// Starts the program.
    pub fn spawn(self) -> io::Result<Run> {
        let master = open_pty_master()?;
        rustix::pty::grantpt(&master).map_err(io::Error::from)?;
        rustix::pty::unlockpt(&master).map_err(io::Error::from)?;
        let name = rustix::pty::ptsname(&master, Vec::new())
            .map_err(io::Error::from)?;
        let slave: OwnedFd = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        rustix::termios::tcsetwinsize(
            &slave,
            Winsize {
                ws_row: 40,
                ws_col: 120,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .map_err(io::Error::from)?;

        let mut command = match self.launcher.split_first() {
            Some((first, rest)) => {
                let mut command = tokio::process::Command::new(first);
                command.args(rest).arg(&self.program);
                command
            }
            None => tokio::process::Command::new(&self.program),
        };
        command.args(&self.args);
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in ENV {
            command.env(key, value);
        }
        for (key, value) in &self.env {
            command.env(key, value);
        }
        let stdin = if self.interactive {
            Stdio::from(slave.try_clone()?)
        } else {
            Stdio::null()
        };
        command
            .stdin(stdin)
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: runs in the child between fork and exec, and calls
        // only `setsid`, `sigaction` and `ioctl`, which are
        // async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                // A session of its own makes the child its process
                // group's leader too, so killing the group by its pid
                // reaches every process it starts.
                rustix::process::setsid()?;
                // When the shell (the session's leader) exits, the kernel
                // hangs the terminal up for its process group; a
                // background job still printing would die of it.
                // Ignoring SIGHUP lets it finish, as it would with pipes.
                let mut ignore: libc::sigaction = std::mem::zeroed();
                ignore.sa_sigaction = libc::SIG_IGN;
                if libc::sigaction(libc::SIGHUP, &ignore, std::ptr::null_mut())
                    != 0
                {
                    return Err(io::Error::last_os_error());
                }
                // stdout (fd 1) is the terminal: make it the session's
                // controlling terminal, so `/dev/tty` works.
                let stdout = BorrowedFd::borrow_raw(1);
                rustix::process::ioctl_tiocsctty(stdout)?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        // The parent's copies of the terminal's slave side go with the
        // command, so the master sees end of file once the process and
        // its children close theirs.
        drop(command);
        let pid = child.id().ok_or_else(|| {
            io::Error::other("the spawned process has no pid")
        })?;
        let pgid = Pid::from_raw(pid as i32)
            .ok_or_else(|| io::Error::other("the spawned process has pid 0"))?;
        // Ensure the spawned process group is killed if any post-spawn setup
        // step fails before `Run` takes ownership of `Killer`.
        struct KillGroupOnDrop(Option<Pid>);
        impl Drop for KillGroupOnDrop {
            fn drop(&mut self) {
                if let Some(pgid) = self.0.take() {
                    Killer { pgid }.kill();
                }
            }
        }
        let mut kill_guard = KillGroupOnDrop(Some(pgid));

        // A program that reads `/dev/tty` (a password prompt) gets end
        // of file at once instead of waiting for input nobody sends: an
        // EOF character in the terminal's (canonical) input queue.
        if !self.interactive {
            let _ = rustix::io::write(&master, b"\x04");
        }

        rustix::io::ioctl_fionbio(&master, true).map_err(io::Error::from)?;
        let input = self
            .interactive
            .then(|| {
                let fd = master.try_clone()?;
                // SAFETY: `fd` is an `OwnedFd` owned by the `AsyncFd` until
                // dropped, so its descriptor stays open and unchanged.
                let async_fd = unsafe {
                    AsyncFd::register_with_interest(fd, Interest::WRITABLE)
                }
                .map_err(io::Error::from)?;
                Ok::<_, io::Error>(Input(Arc::new(async_fd)))
            })
            .transpose()?;
        // SAFETY: `master` is an `OwnedFd` the `AsyncFd` owns from here
        // on, so its descriptor stays open and the same until it drops.
        let master = unsafe {
            AsyncFd::register_with_interest(master, Interest::READABLE)
        }
        .map_err(io::Error::from)?;

        kill_guard.0 = None;

        Ok(Run {
            master,
            child,
            idle: self.idle,
            killer: Killer { pgid },
            input,
            pid,
        })
    }
}

/// A running command.
#[derive(Debug)]
pub struct Run {
    master: AsyncFd<OwnedFd>,
    child: tokio::process::Child,
    idle: Duration,
    killer: Killer,
    input: Option<Input>,
    pid: u32,
}

/// Writes to an [interactive](Command::interactive) program's terminal.
/// Cloneable and `Send`. Writing after the program is gone fails or is
/// dropped.
#[derive(Debug, Clone)]
pub struct Input(Arc<AsyncFd<OwnedFd>>);

impl Input {
    /// Writes all of `bytes` to the terminal, waiting for readiness while
    /// its input queue is full.
    pub async fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let mut guard = self.0.writable().await?;
            match guard.try_io(|inner| {
                rustix::io::write(inner.get_ref(), bytes)
                    .map_err(io::Error::from)
            }) {
                Ok(Ok(0)) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(Ok(n)) => bytes = &bytes[n..],
                Ok(Err(error)) => return Err(error),
                Err(_would_block) => continue,
            }
        }
        Ok(())
    }
}

impl Run {
    /// The process's id, which is also its process group's and its
    /// session's.
    pub fn id(&self) -> u32 {
        self.pid
    }

    pub fn killer(&self) -> Killer {
        self.killer.clone()
    }

    /// Where to write the program's input; `None` unless the command
    /// was [interactive](Command::interactive).
    pub fn input(&self) -> Option<Input> {
        self.input.clone()
    }

    /// Consume the process once. Every byte is delivered before the exit
    /// status, including trailing writes from a grandchild after its parent
    /// exits. Holding the slave open without writing cannot hang a run.
    pub async fn stream(
        mut self,
        mut output: impl FnMut(&[u8]),
    ) -> io::Result<ExitStatus> {
        let mut buffer = vec![0; READ_BUFFER];
        let status = loop {
            tokio::select! {
                status = self.child.wait() => break status?,
                size = read(&self.master, &mut buffer) => match size? {
                    0 => return self.child.wait().await,
                    n => output(&buffer[..n]),
                },
            }
        };
        while let Ok(size) =
            tokio::time::timeout(self.idle, read(&self.master, &mut buffer))
                .await
        {
            match size? {
                0 => break,
                n => output(&buffer[..n]),
            }
        }
        Ok(status)
    }
}

async fn read(
    master: &AsyncFd<OwnedFd>,
    buffer: &mut [u8],
) -> io::Result<usize> {
    master
        .async_io(Interest::READABLE, |fd| {
            match rustix::io::read(fd, &mut *buffer) {
                // Linux reports a hung-up terminal as EIO.
                Err(rustix::io::Errno::IO) => Ok(0),
                result => result.map_err(io::Error::from),
            }
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_pty_master_sets_cloexec() {
        let master = open_pty_master().expect("open PTY master");
        let flags = rustix::io::fcntl_getfd(&master).expect("read fd flags");
        assert!(
            flags.contains(rustix::io::FdFlags::CLOEXEC),
            "PTY master must have FD_CLOEXEC set: {flags:?}"
        );
    }
}
