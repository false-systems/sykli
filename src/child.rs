//! Bounded child processes (WP-11, values ratified 2026-12-28): every
//! one-shot git child and /bin/ps gets a deadline and a per-stream output
//! cap through `wait_bounded`/`output_bounded`, and the persistent
//! `git cat-file --batch` session is bounded per ask in
//! `repo::Session::ask_bounded_within` with the same values. On timeout or
//! over-cap the child is killed and reaped and the failure is said —
//! truncation is a visible gap, never a shorter answer taken as the whole.
//! The reviewer has its own deadline in `review::converse` and shares the
//! cap through `drain` there. Deliberately outside this bound, each its own
//! work package: task execution, the contract emitter's `cargo run`, shell
//! and toolchain probing, `tend`'s `gh` calls, and test helpers.

use std::io::Read;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Per-stream output cap for bounded children (1 MiB, ratified 2026-12-28).
pub(crate) const OUTPUT_CAP: usize = 1 << 20;

/// Deadline for git and /bin/ps children (10 s, ratified 2026-12-28). The
/// reviewer is an AI agent and keeps its own longer deadline in
/// `review::converse` (owner's word 2026-12-28).
pub(crate) const GIT_WAITS: Duration = Duration::from_secs(10);

/// What a capped drain hands back: the bytes read, or the over-cap say.
type Arriving = mpsc::Receiver<Result<Vec<u8>, String>>;

/// Drain `from` on a thread of its own, reading at most `cap + 1` bytes.
/// Past the cap the flag is set so the wait loop can kill the child
/// promptly instead of waiting out the deadline against a full pipe, and
/// the result is the over-cap say.
fn drain_capped(
    mut from: impl Read + Send + 'static,
    cap: usize,
    over: Arc<AtomicBool>,
    who: String,
) -> Arriving {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = from
            .by_ref()
            .take(cap as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{who}: reading its output: {error}"));
        let result = match read {
            Ok(_) if bytes.len() > cap => {
                over.store(true, Ordering::SeqCst);
                Err(format!(
                    "{who} wrote more than {cap} bytes on a stream; stopped and said"
                ))
            }
            Ok(_) => Ok(bytes),
            Err(error) => Err(error),
        };
        // The receiver is gone when the wait was given up: nothing to tell.
        let _ = done.send(result);
    });
    result
}

/// Collect a drain's result within the remaining deadline.
fn collect(result: &Arriving, deadline: Instant, who: &str) -> Result<Vec<u8>, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    match result.recv_timeout(left) {
        Ok(done) => done,
        Err(_) => Err(format!(
            "{who} ended, but something it started still holds its output at the time limit"
        )),
    }
}

/// Wait for `child` within `waits`, reading at most `cap` bytes on each of
/// stdout and stderr. On timeout or over-cap the child is killed and
/// reaped and the failure is returned saying so.
pub(crate) fn wait_bounded(
    mut child: Child,
    who: &str,
    waits: Duration,
    cap: usize,
) -> Result<Output, String> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{who}'s stdout is piped"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("{who}'s stderr is piped"))?;
    let over = Arc::new(AtomicBool::new(false));
    let reader = drain_capped(stdout, cap, over.clone(), who.to_string());
    let said = drain_capped(stderr, cap, over.clone(), who.to_string());
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => return Err(format!("could not wait for {who}: {error}")),
        }
        if over.load(Ordering::SeqCst) {
            // Killed and reaped; a kill that fails leaves a process that
            // already ended. The drains are given up on below.
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{who} wrote more than {cap} bytes on a stream; stopped and said"
            ));
        }
        if started.elapsed() > waits {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{who} did not answer within {} s", waits.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // The same deadline covers reading what it printed: a process it
    // started may hold the pipes open after it ended.
    let deadline = started + waits;
    let stdout = collect(&reader, deadline, who)?;
    let stderr = collect(&said, deadline, who)?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Spawn `command` with no stdin and wait bounded with the git/ps values.
pub(crate) fn output_bounded(command: &mut Command, who: &str) -> Result<Output, String> {
    output_bounded_within(command, who, GIT_WAITS)
}

/// Spawn `command` with no stdin and wait bounded with the given deadline
/// and the shared output cap: a network-paced child (a `gh` read, a fetch)
/// names its own bound, and stays bounded like every other child.
pub(crate) fn output_bounded_within(
    command: &mut Command,
    who: &str,
    waits: Duration,
) -> Result<Output, String> {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start {who}: {error}"))?;
    wait_bounded(child, who, waits, OUTPUT_CAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawned(args: &[&str]) -> Child {
        Command::new("sh")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// WP-11: a child that hangs is killed, reaped and said at the
    /// deadline. The deadline check removed, this test goes red by taking
    /// the child's whole sleep.
    #[test]
    fn a_child_that_hangs_is_killed_reaped_and_said() {
        let started = Instant::now();
        let error = wait_bounded(
            spawned(&["-c", "sleep 5"]),
            "sh",
            Duration::from_millis(300),
            OUTPUT_CAP,
        )
        .unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// WP-11: a child that floods past the cap is stopped and said;
    /// truncation is a visible gap. The cap removed, this test goes red by
    /// reading the flood whole.
    #[test]
    fn a_child_that_floods_is_stopped_at_the_cap_and_said() {
        let started = Instant::now();
        let error = wait_bounded(
            spawned(&["-c", "yes x | head -c 2000000"]),
            "sh",
            Duration::from_secs(30),
            OUTPUT_CAP,
        )
        .unwrap_err();
        assert!(error.contains("wrote more than"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_child_within_the_cap_is_heard_whole() {
        let output = wait_bounded(
            spawned(&["-c", "printf hello"]),
            "sh",
            Duration::from_secs(5),
            OUTPUT_CAP,
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"hello");
    }
}
