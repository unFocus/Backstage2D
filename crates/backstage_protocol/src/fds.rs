//! Passing file descriptors (shared textures) from the stage to the tools
//! process, which the TCP link can't do.
//!
//! The tools process makes the [`pair`] and gives the stage one end as its
//! standard input. Descriptors are all that travels here: `ToTools::Shared`
//! says what they are. The stage sends them before that message, so they're
//! waiting when it's read.

use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, SocketFlags, SocketType, recvmsg, sendmsg, socketpair, sockopt,
};
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::time::Duration;

/// The most descriptors that go at once.
pub const MAX_FDS: usize = 8;

/// How long [`receive`] waits: they should already be there.
const TIMEOUT: Duration = Duration::from_secs(2);

/// How long [`send`] waits for room, when the tools process isn't reading. The
/// stage does nothing else meanwhile, heartbeats included.
const SEND_TIMEOUT: Duration = Duration::from_millis(500);

/// Two connected sockets, `(tools, stage)`. Neither is inherited by a process
/// unless it's handed over.
pub fn pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let (tools, stage) = socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None)?;
    sockopt::set_socket_timeout(&tools, sockopt::Timeout::Recv, Some(TIMEOUT))?;
    sockopt::set_socket_timeout(&stage, sockopt::Timeout::Send, Some(SEND_TIMEOUT))?;
    Ok((tools, stage))
}

/// Sends copies of `fds`, marked as `generation`'s.
pub fn send(socket: impl AsFd, generation: u64, fds: &[impl AsFd]) -> io::Result<()> {
    let fds: Vec<_> = fds.iter().map(AsFd::as_fd).collect();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if fds.len() > MAX_FDS || !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many descriptors"));
    }
    let mark = generation.to_le_bytes();
    sendmsg(socket, &[IoSlice::new(&mark)], &mut control, SendFlags::NOSIGNAL)?;
    Ok(())
}

/// Takes `generation`'s descriptors, which must be `count`. Those of older
/// generations, which nobody took, are closed.
pub fn receive(socket: impl AsFd, generation: u64, count: usize) -> io::Result<Vec<OwnedFd>> {
    loop {
        let (mark, fds) = next(&socket)?;
        if mark == Some(generation) && fds.len() == count {
            return Ok(fds);
        }
        if mark.is_none_or(|mark| mark >= generation) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not the textures that were announced"));
        }
    }
}

/// The next message: its mark, if it has a whole one, and its descriptors.
fn next(socket: impl AsFd) -> io::Result<(Option<u64>, Vec<OwnedFd>)> {
    let mut mark = [0; 8];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let got = recvmsg(socket, &mut [IoSliceMut::new(&mut mark)], &mut control, RecvFlags::CMSG_CLOEXEC)?;
    let mut fds = Vec::new();
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(received) = message {
            fds.extend(received);
        }
    }
    if got.bytes == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // Cut short: it held more than we make room for.
    let whole = got.bytes == mark.len() && !got.flags.intersects(ReturnFlags::TRUNC | ReturnFlags::CTRUNC);
    Ok((whole.then(|| u64::from_le_bytes(mark)), fds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::{Read, Seek, Write};

    /// A file holding `text`, already deleted.
    fn file(name: &str, text: &str) -> File {
        let path = std::env::temp_dir().join(format!("backstage-fds-{name}-{}", std::process::id()));
        let mut file =
            File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file
    }

    #[test]
    fn descriptors_arrive_in_order_and_open_the_same_files() {
        let (tools, stage) = pair().unwrap();
        send(&stage, 7, &[file("a", "one"), file("b", "two")]).unwrap();
        let texts = receive(&tools, 7, 2).unwrap().into_iter().map(|fd| {
            let (mut file, mut text) = (File::from(fd), String::new());
            file.rewind().unwrap();
            file.read_to_string(&mut text).unwrap();
            text
        });
        assert_eq!(texts.collect::<Vec<_>>(), ["one", "two"]);
    }

    #[test]
    fn anything_but_what_was_announced_is_refused() {
        let (tools, stage) = pair().unwrap();
        let kind = |r: io::Result<Vec<OwnedFd>>| r.unwrap_err().kind();
        send(&stage, 9, &[file("new", "")]).unwrap();
        assert_eq!(kind(receive(&tools, 2, 1)), io::ErrorKind::InvalidData, "a later generation's");
        send(&stage, 2, &[file("few", "")]).unwrap();
        assert_eq!(kind(receive(&tools, 2, 2)), io::ErrorKind::InvalidData, "too few");
        let many: Vec<File> = (0..=MAX_FDS).map(|_| file("many", "")).collect();
        assert!(send(&stage, 3, &many).is_err());
        drop(stage);
        assert_eq!(kind(receive(&tools, 3, 1)), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn descriptors_nobody_took_are_skipped() {
        let (tools, stage) = pair().unwrap();
        for generation in 1..=3 {
            send(&stage, generation, &[file("some", "")]).unwrap();
        }
        assert_eq!(receive(&tools, 3, 1).unwrap().len(), 1);
    }

    #[test]
    fn a_message_with_more_in_it_is_refused() {
        let (tools, stage) = pair().unwrap();
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        let some = file("long", "");
        let fds = [some.as_fd()];
        assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
        let long = [1u64.to_le_bytes(), [0; 8]].concat();
        sendmsg(&stage, &[IoSlice::new(&long)], &mut control, SendFlags::empty()).unwrap();
        assert_eq!(receive(&tools, 1, 1).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// An editor that doesn't read can't hang the stage.
    #[test]
    fn sending_to_nobody_ends() {
        let (_tools, stage) = pair().unwrap();
        let some = [file("full", "")];
        let full = (0..100_000).find_map(|n| send(&stage, n, &some).err()).expect("there's a limit");
        assert_eq!(full.kind(), io::ErrorKind::WouldBlock);
    }

    /// A stage that announces textures without sending them can't hang the
    /// editor's side.
    #[test]
    fn waiting_for_descriptors_ends() {
        let (tools, _stage) = pair().unwrap();
        assert_eq!(receive(&tools, 1, 1).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }
}
