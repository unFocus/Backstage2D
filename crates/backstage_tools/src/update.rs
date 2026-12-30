//! Tells the user that a newer build is out. It only says so, and opens its
//! page: nothing is downloaded or installed.
//!
//! At most once a day, when the editor starts, and only if the user said yes,
//! it reads [`LATEST`], a small file on the project's site that names the
//! newest version. The request says that it comes from Backstage2D, and
//! nothing about the user, their projects, or the version they have.
//!
//! The system's `curl` makes the request (macOS and Windows 11 have one), so
//! the editor needs no network or TLS code of its own.

use serde::Deserialize;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use std::{fs, io, thread};

/// Names the newest build. Every editor that's out there keeps asking for
/// this address.
const LATEST: &str = "https://www.backstage2d.org/releases/latest.json";

/// Reads this address in its place, and turns the check on in a build that
/// has none. For trying it out.
const URL_ENV: &str = "BACKSTAGE_UPDATE_URL";

/// Keeps the last answer. Its age says when that was.
const ANSWER_FILE: &str = "latest_build.json";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A build, as the site's file names it. It may say more, for later editors.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Build {
    /// `1.2.3`.
    pub version: String,
    /// Where to get it.
    pub page: String,
}

/// The address given in [`URL_ENV`], if any.
fn given() -> Option<String> {
    std::env::var(URL_ENV).ok().filter(|url| !url.is_empty())
}

/// Whether this editor can check, and so has the setting for it: one built to
/// go to other machines can, and one built in a checkout can't.
pub fn available() -> bool {
    given().is_some() || crate::starter::engine_rev().is_some()
}

/// Looks for a newer build in the background, and calls `found` from there if
/// there's one. Failing (offline, say) is silent but for a line on stderr.
pub fn check(found: impl FnOnce(Build) + Send + 'static) {
    if !available() {
        return;
    }
    thread::spawn(move || {
        let answer = match (given(), backstage_protocol::dirs::cache_dir()) {
            // Asked every time, and kept apart from the site's answer.
            (Some(address), _) => fetch(&address).unwrap_or_else(|e| {
                complain(&e);
                String::new()
            }),
            (None, Ok(dir)) => latest(&dir.join(ANSWER_FILE), SystemTime::now(), || fetch(LATEST)),
            // With nowhere to keep when it asked, it would ask at every start.
            (None, Err(e)) => return complain(&e),
        };
        if let Some(build) = newer(&answer, env!("CARGO_PKG_VERSION")) {
            found(build);
        }
    });
}

fn complain(e: &dyn std::fmt::Display) {
    eprintln!("checking for a new build: {e}");
}

/// The answer kept in `kept`, or a new one from `fetch` if that's a day old.
/// A failure counts as a check too: it leaves the last answer for another day.
/// Without a file to say when it asked, it doesn't ask.
fn latest(kept: &Path, now: SystemTime, fetch: impl FnOnce() -> io::Result<String>) -> String {
    let last = fs::read_to_string(kept).unwrap_or_default();
    if !due(kept, now) {
        return last;
    }
    let keep = |answer: &str| {
        kept.parent().map_or(Ok(()), fs::create_dir_all)?;
        fs::write(kept, answer)
    };
    if let Err(e) = keep(&last) {
        complain(&e);
        return last;
    }
    match fetch() {
        Ok(answer) => {
            if let Err(e) = keep(&answer) {
                complain(&e);
            }
            answer
        }
        Err(e) => {
            complain(&e);
            last
        }
    }
}

/// Whether the last check, if any, is a day ago. A time to come (the clock
/// was set back) doesn't count.
fn due(kept: &Path, now: SystemTime) -> bool {
    let last = fs::metadata(kept).and_then(|file| file.modified());
    !last.is_ok_and(|last| now.duration_since(last).is_ok_and(|age| age < DAY))
}

fn fetch(address: &str) -> io::Result<String> {
    let mut curl = Command::new("curl");
    // `--disable`: without the user's own curl settings, which could add to
    // what it sends. It must come first.
    curl.args(["--disable", "--silent", "--show-error", "--fail", "--location"])
        // An address that's secure stays so, wherever it's sent on to.
        .args(["--proto-redir", "=https"])
        .args(["--max-time", "15", "--max-filesize", "65536"])
        .args(["--user-agent", "Backstage2D", "--", address])
        .stdin(Stdio::null());
    crate::bundle::restore(&mut curl);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut curl, CREATE_NO_WINDOW);
    }
    let output = curl.output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

/// The build that `answer` names, if it's newer than `current`. Only a web
/// page can be opened: the address comes from outside.
fn newer(answer: &str, current: &str) -> Option<Build> {
    let build: Build = serde_json::from_str(answer).ok()?;
    let is_newer = number(&build.version)? > number(current)?;
    (is_newer && build.page.starts_with("https://")).then_some(build)
}

fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"version": "0.10.0", "page": "https://example.org/new", "notes": "More"}"#;

    #[test]
    fn only_a_newer_build_is_told() {
        let build = newer(ANSWER, "0.9.3").unwrap();
        assert_eq!((build.version.as_str(), build.page.as_str()), ("0.10.0", "https://example.org/new"));
        assert_eq!(newer(ANSWER, "0.10.0"), None);
        assert_eq!(newer(ANSWER, "1.0.0"), None);
    }

    #[test]
    fn an_answer_that_makes_no_sense_is_ignored() {
        for answer in [
            "",
            "<html>Not found</html>",
            r#"{"version": "next", "page": "https://example.org"}"#,
            r#"{"version": "2.0", "page": "https://example.org"}"#,
            r#"{"version": "2.0.0"}"#,
            r#"{"version": "2.0.0", "page": "file:///Applications/Other.app"}"#,
        ] {
            assert_eq!(newer(answer, "0.1.0"), None, "{answer}");
        }
    }

    #[test]
    fn the_site_is_asked_once_a_day_even_when_that_fails() {
        let dir = std::env::temp_dir().join(format!("bs2d-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let kept = dir.join("cache").join(ANSWER_FILE);
        let unasked = || panic!("asked again");
        let now = SystemTime::now();
        let offline = || Err(io::Error::other("offline"));
        assert_eq!(latest(&kept, now, offline), "");
        assert_eq!(latest(&kept, now + DAY / 2, unasked), "");
        assert_eq!(latest(&kept, now + 2 * DAY, || Ok("one".into())), "one");
        assert_eq!(latest(&kept, now + DAY / 2, unasked), "one");
        // The last answer outlives a failure, and is still told.
        assert_eq!(latest(&kept, now + 2 * DAY, offline), "one");
        assert_eq!(latest(&kept, now + DAY / 2, unasked), "one");
        // Nowhere to write down that it asked.
        assert_eq!(latest(&kept.join("in a file"), now, unasked), "");
        // The clock was a week ahead, and was set right.
        assert!(due(&kept, now - 7 * DAY));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn curl_reads_an_address_or_says_why_not() {
        let file = std::env::temp_dir().join(format!("bs2d-update-{}.json", std::process::id()));
        fs::write(&file, ANSWER).unwrap();
        let path = file.to_string_lossy().replace('\\', "/");
        let address = format!("file:///{}", path.trim_start_matches('/'));
        assert_eq!(fetch(&address).unwrap(), ANSWER);
        fs::remove_file(&file).unwrap();
        assert!(!fetch(&address).unwrap_err().to_string().is_empty());
    }
}
