//! A child process's stderr, followed on a thread of its own: each line is
//! copied to the editor's stderr (where the stage's and player's logs have
//! always gone), and the last few are kept to explain how the child ended.
//! The stage's supervisor and Play both use it. A build's is kept whole.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::{Arc, Mutex};

/// Which of a child's lines are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// The last few.
    Last(usize),
    /// All of them, up to about this many bytes. Past that, the first and
    /// the last half of it, with a line between that says what was left out.
    Whole(usize),
}

/// The lines kept so far.
struct Kept {
    keep: Keep,
    /// The beginning, for [`Keep::Whole`]: it stops growing at the first
    /// line that doesn't fit.
    first: Vec<String>,
    first_bytes: usize,
    last: VecDeque<String>,
    last_bytes: usize,
    /// How many lines were left out between the two.
    dropped: usize,
}

impl Kept {
    fn new(keep: Keep) -> Self {
        Self { keep, first: Vec::new(), first_bytes: 0, last: VecDeque::new(), last_bytes: 0, dropped: 0 }
    }

    fn push(&mut self, line: String) {
        // Its newline counts, so empty lines have a size too.
        let size = line.len() + 1;
        if let Keep::Whole(bytes) = self.keep
            && self.last.is_empty()
            && self.dropped == 0
            && self.first_bytes + size <= bytes / 2
        {
            self.first_bytes += size;
            return self.first.push(line);
        }
        self.last_bytes += size;
        self.last.push_back(line);
        while match self.keep {
            Keep::Last(lines) => self.last.len() > lines,
            Keep::Whole(bytes) => self.last_bytes > bytes / 2,
        } {
            let Some(line) = self.last.pop_front() else { break };
            self.last_bytes -= line.len() + 1;
            self.dropped += 1;
        }
    }

    fn lines(&self) -> Vec<String> {
        let left_out = (matches!(self.keep, Keep::Whole(_)) && self.dropped > 0)
            .then(|| format!("[… {} lines left out …]", self.dropped));
        self.first.iter().cloned().chain(left_out).chain(self.last.iter().cloned()).collect()
    }
}

/// A child's stderr, as far as it has been read.
#[derive(Clone)]
pub struct StderrTail(Arc<Mutex<Tail>>);

struct Tail {
    kept: Kept,
    closed: bool,
}

impl StderrTail {
    /// Reads `stderr` on a new thread named `thread` until it closes, which
    /// for a child's stderr means the child exited. Each line goes to our
    /// stderr after `prefix`, then to `each`, and those `keep` says are kept.
    /// Once it closes, `then` runs on that thread with the kept lines.
    pub fn follow(
        stderr: impl Read + Send + 'static,
        thread: String,
        prefix: &'static str,
        keep: Keep,
        mut each: impl FnMut(&str) + Send + 'static,
        then: impl FnOnce(Vec<String>) + Send + 'static,
    ) -> io::Result<Self> {
        let this = Self(Arc::new(Mutex::new(Tail { kept: Kept::new(keep), closed: false })));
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
                each(&line);
                shared.0.lock().unwrap().kept.push(line);
            }
            let lines = {
                let mut tail = shared.0.lock().unwrap();
                tail.closed = true;
                tail.kept.lines()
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

    /// The kept lines of those read so far, oldest first.
    pub fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().kept.lines()
    }
}

#[cfg(test)]
mod tests {
    use super::{Keep, StderrTail};
    use std::sync::mpsc;
    use std::time::Duration;

    fn follow(text: &'static str, keep: usize) -> (StderrTail, Vec<String>) {
        follow_bytes(text.as_bytes(), Keep::Last(keep))
    }

    fn follow_bytes(text: &'static [u8], keep: Keep) -> (StderrTail, Vec<String>) {
        let (tx, rx) = mpsc::channel();
        let tail = StderrTail::follow(
            text,
            "test-tail".into(),
            "test: ",
            keep,
            |_| {},
            move |lines| {
                tx.send(lines).unwrap();
            },
        )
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
        let (_, lines) = follow_bytes(b"one\r\ncaf\xe9\n\nfour\n", Keep::Last(5));
        assert_eq!(lines, ["one", "caf\u{fffd}", "", "four"]);
    }

    #[test]
    fn whole_output_is_kept_until_it_is_too_long() {
        let text = b"one\ntwo\n\nthree\nfour\nfive\nsix\n";
        let (_, lines) = follow_bytes(text, Keep::Whole(1000));
        assert_eq!(lines, ["one", "two", "", "three", "four", "five", "six"]);
        // Ten bytes at each end: "one two" and the empty line, "five six".
        let (_, lines) = follow_bytes(text, Keep::Whole(20));
        assert_eq!(lines, ["one", "two", "", "[… 2 lines left out …]", "five", "six"]);
        // One line longer than all there's room for.
        let (_, lines) = follow_bytes(b"one\na very long line indeed\n", Keep::Whole(10));
        assert_eq!(lines, ["one", "[… 1 lines left out …]"]);
    }

    #[test]
    fn each_line_is_passed_on_as_it_is_read() {
        let (tx, rx) = mpsc::channel();
        let each = move |line: &str| tx.send(line.to_owned()).unwrap();
        StderrTail::follow(&b"one\ntwo\n"[..], "test-each".into(), "test: ", Keep::Last(0), each, drop)
            .unwrap();
        assert_eq!(rx.iter().collect::<Vec<_>>(), ["one", "two"]);
    }

    #[test]
    fn keeping_none_keeps_nothing() {
        let (tail, lines) = follow("one\n", 0);
        assert!(lines.is_empty());
        assert!(tail.lines().is_empty());
    }
}
