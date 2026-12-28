//! A child process's stderr, followed on a thread of its own: each line is
//! copied to the editor's stderr (where the stage's and player's logs have
//! always gone), and the last few are kept to explain how the child ended.
//! The stage's supervisor and Play both use it.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::{Arc, Mutex};

/// The end of a child's stderr, as far as it has been read.
#[derive(Clone)]
pub struct StderrTail(Arc<Mutex<Tail>>);

#[derive(Default)]
struct Tail {
    lines: VecDeque<String>,
    closed: bool,
}

impl StderrTail {
    /// Reads `stderr` on a new thread named `thread` until it closes, which
    /// for a child's stderr means the child exited. Each line goes to our
    /// stderr after `prefix`, and the last `keep` are kept. Once it closes,
    /// `then` runs on that thread with the kept lines.
    pub fn follow(
        stderr: impl Read + Send + 'static,
        thread: String,
        prefix: &'static str,
        keep: usize,
        then: impl FnOnce(Vec<String>) + Send + 'static,
    ) -> io::Result<Self> {
        let this = Self(Arc::default());
        let shared = this.clone();
        std::thread::Builder::new().name(thread).spawn(move || {
            let mut stderr = BufReader::new(stderr);
            let mut bytes = Vec::new();
            // As bytes: a game may write anything, and one that's no longer
            // read from fails at its next line.
            while stderr.read_until(b'\n', &mut bytes).is_ok_and(|read| read > 0) {
                let line = String::from_utf8_lossy(&bytes);
                let line = line.strip_suffix('\n').unwrap_or(&line);
                let line = line.strip_suffix('\r').unwrap_or(line).to_owned();
                bytes.clear();
                eprintln!("{prefix}{line}");
                let mut tail = shared.0.lock().unwrap();
                if tail.lines.len() == keep {
                    tail.lines.pop_front();
                }
                if keep > 0 {
                    tail.lines.push_back(line);
                }
            }
            let lines = {
                let mut tail = shared.0.lock().unwrap();
                tail.closed = true;
                Vec::from(tail.lines.clone())
            };
            then(lines);
        })?;
        Ok(this)
    }

    /// Whether the stream has closed: the child has exited, and every line
    /// it wrote is in [`Self::lines`].
    pub fn closed(&self) -> bool {
        self.0.lock().unwrap().closed
    }

    /// The last lines read so far, oldest first.
    pub fn lines(&self) -> Vec<String> {
        Vec::from(self.0.lock().unwrap().lines.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::StderrTail;
    use std::sync::mpsc;
    use std::time::Duration;

    fn follow(text: &'static str, keep: usize) -> (StderrTail, Vec<String>) {
        follow_bytes(text.as_bytes(), keep)
    }

    fn follow_bytes(text: &'static [u8], keep: usize) -> (StderrTail, Vec<String>) {
        let (tx, rx) = mpsc::channel();
        let tail = StderrTail::follow(text, "test-tail".into(), "test: ", keep, move |lines| {
            tx.send(lines).unwrap();
        })
        .unwrap();
        let lines = rx.recv_timeout(Duration::from_secs(5)).expect("`then` ran once the stream closed");
        (tail, lines)
    }

    #[test]
    fn keeps_the_last_lines_and_says_when_the_stream_closed() {
        let (tail, lines) = follow("one\ntwo\nthree\nfour\n", 2);
        assert_eq!(lines, ["three", "four"]);
        assert!(tail.closed());
        assert_eq!(tail.lines(), ["three", "four"]);
    }

    #[test]
    fn a_last_line_without_a_newline_still_counts() {
        let (_, lines) = follow("one\ntwo", 5);
        assert_eq!(lines, ["one", "two"]);
    }

    #[test]
    fn a_line_that_isnt_utf_8_doesnt_end_the_reading() {
        let (_, lines) = follow_bytes(b"one\r\ncaf\xe9\n\nfour\n", 5);
        assert_eq!(lines, ["one", "caf\u{fffd}", "", "four"]);
    }

    #[test]
    fn keeping_none_keeps_nothing() {
        let (tail, lines) = follow("one\n", 0);
        assert!(lines.is_empty());
        assert!(tail.lines().is_empty());
    }
}
