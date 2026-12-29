//! `heiko_terminal_pty::Command`: programs under a pseudo-terminal
//! (`docs/decisions/0010-terminal-rendering.md`). Real processes, on a
//! normal, unpaused runtime.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
#![cfg(unix)]

use std::{
    path::Path,
    time::{Duration, Instant},
};

use heiko_terminal_pty::Command;

#[derive(Debug)]
struct Collected {
    output: Vec<u8>,
    status: std::process::ExitStatus,
}

impl Collected {
    fn all_text(&self) -> String {
        String::from_utf8(self.output.clone())
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn code(&self) -> Option<i32> {
        self.status.code()
    }
}

fn sh(script: &str) -> Command {
    Command::new("/bin/sh").arg("-c").arg(script)
}

async fn collect(command: Command) -> Collected {
    let mut output = Vec::new();
    let status = command
        .spawn()
        .unwrap()
        .stream(|chunk| output.extend_from_slice(chunk))
        .await
        .unwrap();
    Collected { output, status }
}

fn process_alive(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

async fn wait_until_dead(pid: i32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while process_alive(pid) {
        assert!(Instant::now() < deadline, "pid {pid} still alive");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// stdout and stderr are the terminal; stdin is not.
#[tokio::test(flavor = "multi_thread")]
async fn stdout_and_stderr_are_a_terminal_and_stdin_is_not() {
    let run = collect(sh(
        "[ -t 1 ] && echo out-tty; [ -t 2 ] && echo err-tty >&2; [ -t 0 ] || echo in-not-tty",
    ))
    .await;
    assert_eq!(run.all_text(), "out-tty\nerr-tty\nin-not-tty\n");
    assert_eq!(run.code(), Some(0));
}

/// The terminal is 120 by 40, `TERM` is `xterm-256color`, and pagers
/// are `cat`. The size is read through `/dev/tty`, which opens only
/// because the terminal is the process's controlling terminal.
#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_has_a_fixed_size_and_environment() {
    let run = collect(sh(
        "stty size < /dev/tty; echo \"$TERM $PAGER $GIT_PAGER $MANPAGER $LESS\"",
    ))
    .await;
    assert_eq!(run.all_text(), "40 120\nxterm-256color cat cat cat -FRX\n");
}

/// A launcher runs first, with the program and its arguments after its
/// own words.
#[tokio::test(flavor = "multi_thread")]
async fn a_launcher_runs_the_program_after_its_words() {
    let run = collect(
        Command::new("/bin/sh")
            .arg("-c")
            .arg("echo \"$0 $LAUNCHED\"")
            .arg("zero")
            .through(["/usr/bin/env", "LAUNCHED=yes"]),
    )
    .await;
    assert_eq!(run.all_text(), "zero yes\n");
    assert_eq!(run.code(), Some(0));
}

/// A program reading stdin sees end of file at once, and so does one
/// reading `/dev/tty`: neither waits for input nobody sends.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_does_not_wait() {
    let started = Instant::now();
    let run = collect(sh(
        "read a; echo \"stdin $?\"; read b < /dev/tty; echo \"tty $?\"",
    ))
    .await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(run.all_text(), "stdin 1\ntty 1\n");
}

/// A large write reaches the consumer exactly once and in order.
#[tokio::test(flavor = "multi_thread")]
async fn every_byte_arrives_in_order_and_the_text_is_whole() {
    let run = collect(sh("seq 1 30000")).await;
    let expected: String = (1..=30_000).map(|i| format!("{i}\n")).collect();
    assert_eq!(run.output, expected.replace('\n', "\r\n").into_bytes());
    assert_eq!(run.all_text(), expected);
}

/// The exit status is reported, and a signal shows as one.
#[tokio::test(flavor = "multi_thread")]
async fn the_exit_status_is_reported() {
    assert_eq!(collect(sh("echo x; exit 3")).await.code(), Some(3));
    let killed = collect(sh("kill -KILL $$")).await;
    use std::os::unix::process::ExitStatusExt;
    let status = killed.status;
    assert_eq!(status.signal(), Some(9));
}

/// Killing the run kills its whole process group, grandchildren
/// included, and the run still ends with what was printed before.
#[tokio::test(flavor = "multi_thread")]
async fn killing_the_run_kills_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("pid");
    let run = sh(&format!(
        "echo before; sleep 20 & echo $! > {}; wait",
        pidfile.display()
    ))
    .spawn()
    .unwrap();
    let killer = run.killer();
    let started = Instant::now();
    let pidfile_watch = pidfile.clone();
    tokio::spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if std::fs::read_to_string(&pidfile_watch)
                .is_ok_and(|s| !s.trim().is_empty())
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "child shell never wrote pidfile"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        killer.kill();
    });
    let mut output = Vec::new();
    let status = run
        .stream(|bytes| output.extend_from_slice(bytes))
        .await
        .unwrap();
    assert!(!status.success());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(output, b"before\r\n");
    let pid: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    wait_until_dead(pid, Duration::from_secs(2)).await;
}

/// Output a grandchild writes just after the process exits is still
/// read.
#[tokio::test(flavor = "multi_thread")]
async fn late_output_from_a_grandchild_is_read() {
    let run = collect(sh("(sleep 0.05; echo late) & echo early")).await;
    assert_eq!(run.all_text(), "early\nlate\n");
}

/// An interactive program reads what is written to its input, and a
/// control character reaches it as the terminal's signal.
#[tokio::test(flavor = "multi_thread")]
async fn an_interactive_program_reads_its_input() {
    let run =
        // The trap is set before the echo the test answers with ^C.
        sh("trap 'echo int; exit 3' INT; read line; echo got:$line; \
                      while :; do sleep 0.05; done")
        .interactive(true)
        .spawn()
        .unwrap();
    let input = run.input().expect("interactive");
    input.write(b"hello\n").await.unwrap();
    let mut seen = String::new();
    let (got_line, wait_for_line) = tokio::sync::oneshot::channel();
    let mut ready = Some(got_line);
    let stream = run.stream(|bytes| {
        seen.push_str(&String::from_utf8_lossy(bytes));
        if seen.contains("got:hello")
            && let Some(signal) = ready.take()
        {
            signal.send(()).unwrap();
        }
    });
    let interrupt = async {
        wait_for_line.await.unwrap();
        input.write(b"\x03").await.unwrap();
    };
    let (status, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(stream, interrupt)
    })
    .await
    .expect("program timed out");
    assert_eq!(status.unwrap().code(), Some(3), "{seen:?}");
    assert!(seen.contains("int"), "{seen:?}");
    // A command that is not interactive has no input to write to.
    let done = sh("true").spawn().unwrap();
    assert!(done.input().is_none());
    assert!(done.stream(|_| {}).await.unwrap().success());
}
