//! Small packets with fds on a Unix SEQPACKET socket. All safe Rust.
use rustix::net::*;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
pub fn pair() -> (OwnedFd, OwnedFd) {
    socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap()
}
pub fn send(s: impl AsFd, words: &[u64], fds: &[BorrowedFd]) -> rustix::io::Result<()> {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
    let mut anc = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() { assert!(anc.push(SendAncillaryMessage::ScmRights(fds))); }
    sendmsg(s, &[IoSlice::new(&bytes)], &mut anc, SendFlags::NOSIGNAL).map(|_| ())
}
/// None when the peer is gone.
pub fn recv(s: impl AsFd) -> Option<(Vec<u64>, Vec<OwnedFd>)> {
    let mut buf = vec![0u8; 8192];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
    let mut anc = RecvAncillaryBuffer::new(&mut space);
    let n = recvmsg(s, &mut [IoSliceMut::new(&mut buf)], &mut anc, RecvFlags::CMSG_CLOEXEC).ok()?.bytes;
    if n == 0 { return None; }
    let fds = anc.drain().flat_map(|m| match m { RecvAncillaryMessage::ScmRights(f) => f.collect::<Vec<_>>(), _ => vec![] }).collect();
    Some((buf[..n].chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect(), fds))
}
