//! Opening the stage link: a loopback TCP connection that the stage proves
//! it may use.
//!
//! The tools process listens on `127.0.0.1` (never another interface) and
//! starts the stage with the address as `--connect <addr>` and a random
//! [`Token`] in [`TOKEN_ENV`]. Right after connecting, before any message,
//! the stage writes the token's 16 raw bytes. The tools process drops any
//! connection that doesn't send them, so another local program can't pose as
//! the stage, and nothing is parsed from a peer that hasn't proved itself.
//! See ADR 0002's transport section.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// The environment variable that carries the token to the stage, as hex.
/// The environment, unlike the command line, isn't visible to other users.
pub const TOKEN_ENV: &str = "BACKSTAGE_STAGE_TOKEN";

/// A shared secret for one stage session.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Token(pub [u8; 16]);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parses 32 hex digits.
    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(Self(bytes))
    }

    /// Writes the token as the connection's preamble.
    pub fn send(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&self.0)?;
        w.flush()
    }

    /// Reads a preamble and checks that it is this token. A wrong token is
    /// `PermissionDenied`.
    pub fn expect(&self, r: &mut impl Read) -> io::Result<()> {
        let mut got = [0u8; 16];
        r.read_exact(&mut got)?;
        // Compare every byte, so the time taken says nothing about where a
        // guess went wrong.
        let diff = got.iter().zip(&self.0).fold(0u8, |acc, (a, b)| acc | (a ^ b));
        if diff == 0 {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "wrong stage token"))
        }
    }
}

/// How long a new connection has to send its token.
const PREAMBLE_TIMEOUT: Duration = Duration::from_secs(2);

/// Listens on a free loopback port. Pass the stage `listener.local_addr()`.
pub fn listen() -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
}

/// Waits up to `timeout` for a connection that sends `token`, and returns
/// it ready for messages (blocking, no delay). Connections with a wrong or
/// missing token are dropped and the wait goes on, so a stray connection
/// can't keep the stage out. Fails with `TimedOut` if none came.
pub fn accept(listener: &TcpListener, token: &Token, timeout: Duration) -> io::Result<TcpStream> {
    accept_until(listener, token, timeout, &|| false)
}

/// [`accept`] that also stops waiting, with `NotConnected`, as soon as
/// `gone` says the peer can no longer connect (the stage process exited).
pub fn accept_until(
    listener: &TcpListener,
    token: &Token,
    timeout: Duration,
    gone: &dyn Fn() -> bool,
) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let left = deadline.saturating_duration_since(Instant::now());
                // Accepted sockets may inherit non-blocking from the listener.
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(left.clamp(Duration::from_millis(1), PREAMBLE_TIMEOUT)))?;
                if token.expect(&mut stream).is_ok() {
                    stream.set_read_timeout(None)?;
                    stream.set_nodelay(true)?;
                    return Ok(stream);
                }
            }
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
            Err(_) => {}
        }
        if gone() {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "gone before connecting"));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: Token = Token([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0xa, 0xb, 0xc, 0xd, 0xe, 0xff]);

    #[test]
    fn hex_round_trips() {
        assert_eq!(TOKEN.to_hex(), "000102030405060708090a0b0c0d0eff");
        assert_eq!(Token::from_hex(&TOKEN.to_hex()), Some(TOKEN));
        assert_eq!(Token::from_hex("000102030405060708090A0B0C0D0EFF"), Some(TOKEN));
    }

    #[test]
    fn bad_hex_is_rejected() {
        assert_eq!(Token::from_hex(""), None);
        assert_eq!(Token::from_hex("00"), None);
        assert_eq!(Token::from_hex(&"0".repeat(34)), None);
        assert_eq!(Token::from_hex(&"g".repeat(32)), None);
        assert_eq!(Token::from_hex(&"+0".repeat(16)), None);
        assert_eq!(Token::from_hex(&"é".repeat(16)), None);
    }

    #[test]
    fn the_right_preamble_is_accepted() {
        let mut wire = Vec::new();
        TOKEN.send(&mut wire).unwrap();
        assert_eq!(wire.len(), 16);
        TOKEN.expect(&mut wire.as_slice()).unwrap();
    }

    #[test]
    fn a_wrong_preamble_is_refused() {
        let mut wire = TOKEN.0;
        wire[15] ^= 1;
        let err = TOKEN.expect(&mut wire.as_slice()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn accept_skips_impostors_and_takes_the_token_holder() {
        let listener = listen().unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback());
        let client = std::thread::spawn(move || {
            // A wrong token, then one that says nothing and hangs up.
            let mut wrong = TcpStream::connect(addr).unwrap();
            Token([7; 16]).send(&mut wrong).unwrap();
            drop(TcpStream::connect(addr).unwrap());
            let mut right = TcpStream::connect(addr).unwrap();
            TOKEN.send(&mut right).unwrap();
            right.write_all(b"hi").unwrap();
            // Kept open until the other side has read.
            let mut done = [0u8; 1];
            right.read_exact(&mut done).unwrap();
            drop(wrong);
        });
        let mut stream = accept(&listener, &TOKEN, Duration::from_secs(20)).unwrap();
        let mut hi = [0u8; 2];
        stream.read_exact(&mut hi).unwrap();
        assert_eq!(&hi, b"hi");
        stream.write_all(b".").unwrap();
        client.join().unwrap();
    }

    #[test]
    fn accept_times_out_without_the_token() {
        let listener = listen().unwrap();
        let addr = listener.local_addr().unwrap();
        let mut wrong = TcpStream::connect(addr).unwrap();
        Token([7; 16]).send(&mut wrong).unwrap();
        let err = accept(&listener, &TOKEN, Duration::from_millis(300)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn accept_stops_waiting_once_the_peer_is_gone() {
        let listener = listen().unwrap();
        let start = Instant::now();
        let err = accept_until(&listener, &TOKEN, Duration::from_secs(20), &|| true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotConnected);
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    }

    #[test]
    fn a_short_preamble_is_refused() {
        let err = TOKEN.expect(&mut &TOKEN.0[..8]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }
}
