//! Passing Mach port send rights (IOSurfaces) from the stage to the tools
//! process, which the TCP link can't do.
//!
//! The tools process makes a [`channel`] (a Mach receive right) and hands a
//! send right to the stage at spawn time through a free slot of the task's
//! registered initial ports (`mach_ports_register` / `mach_ports_lookup`),
//! without deprecated `bootstrap_register` or a launchd plist. Only IOSurface
//! send rights travel here, as out-of-line port descriptors (`mach_msg`);
//! `ToTools::SharedIoSurface` says what they are. The stage sends them before
//! that message, so they're waiting when it's read, and the kernel keeps each
//! in-flight IOSurface alive until the editor looks it up and deallocates the
//! port right.

use std::ffi::c_void;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The most ports that go in one message.
pub const MAX_PORTS: usize = 8;

/// Environment variable naming which `mach_ports_register` slot carries the
/// stage's send right.
pub const SLOT_ENV: &str = "BACKSTAGE_MACH_PORT_SLOT";

/// How long [`Receiver::receive`] waits: they should already be there.
const TIMEOUT: Duration = Duration::from_secs(2);

/// How long [`Sender::send`] waits for queue room, when the tools process
/// isn't reading. The stage does nothing else meanwhile, heartbeats included.
const SEND_TIMEOUT: Duration = Duration::from_millis(500);

/// Messages queued on the receive port before [`Sender::send`] blocks. Above
/// `MACH_PORT_QLIMIT_DEFAULT` (5) so a burst of resizes never stalls the stage.
const QUEUE_LIMIT: u32 = 64;

/// Identifies our OOL-ports messages on the channel.
const MSG_ID: MachMsgId = 0x4253_3244; // "BS2D"

type MachPort = u32;
type KernReturn = i32;
type MachMsgBits = u32;
type MachMsgSize = u32;
type MachMsgId = i32;
type MachMsgOption = i32;
type MachMsgTimeout = u32;
type MachMsgTypeNumber = u32;
type VmAddress = usize;
type VmSize = usize;

const KERN_SUCCESS: KernReturn = 0;
const MACH_PORT_NULL: MachPort = 0;
const MACH_PORT_DEAD: MachPort = u32::MAX;
const MACH_PORT_RIGHT_RECEIVE: u32 = 1;
const MACH_MSG_TYPE_COPY_SEND: u8 = 19;
const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;
const MACH_MSGH_BITS_COMPLEX: MachMsgBits = 0x8000_0000;
const MACH_MSG_PHYSICAL_COPY: u8 = 0;
const MACH_MSG_OOL_PORTS_DESCRIPTOR: u8 = 2;

const MACH_SEND_MSG: MachMsgOption = 0x0000_0001;
const MACH_RCV_MSG: MachMsgOption = 0x0000_0002;
const MACH_SEND_TIMEOUT: MachMsgOption = 0x0000_0010;
const MACH_RCV_TIMEOUT: MachMsgOption = 0x0000_0100;

const MACH_SEND_INVALID_DEST: KernReturn = 0x1000_0003;
const MACH_SEND_TIMED_OUT: KernReturn = 0x1000_0004;
const MACH_SEND_INTERRUPTED: KernReturn = 0x1000_0007;
const MACH_SEND_NO_BUFFER: KernReturn = 0x1000_000d;
const MACH_RCV_TIMED_OUT: KernReturn = 0x1000_4003;
const MACH_RCV_TOO_LARGE: KernReturn = 0x1000_4004;
const MACH_RCV_INTERRUPTED: KernReturn = 0x1000_4005;

const MACH_PORT_LIMITS_INFO: i32 = 1;
const MACH_PORT_LIMITS_INFO_COUNT: MachMsgTypeNumber = 1;
const TASK_PORT_REGISTER_MAX: usize = 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct MachPortLimits {
    mpl_qlimit: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MachMsgHeader {
    msgh_bits: MachMsgBits,
    msgh_size: MachMsgSize,
    msgh_remote_port: MachPort,
    msgh_local_port: MachPort,
    msgh_voucher_port: MachPort,
    msgh_id: MachMsgId,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MachMsgBody {
    msgh_descriptor_count: MachMsgSize,
}

#[cfg(target_pointer_width = "64")]
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct MachMsgOolPortsDescriptor {
    address: *const c_void,
    deallocate: u8,
    copy: u8,
    disposition: u8,
    type_: u8,
    count: MachMsgSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MachMsgTrailer {
    msgh_trailer_type: u32,
    msgh_trailer_size: u32,
}

// XNU packs Mach messages to 4 bytes (`#pragma pack(push, 4)` in
// `<mach/message.h>`). `generation` is stored as `[u8; 8]` so reading it never
// forms an unaligned reference.
#[repr(C, packed(4))]
struct SendMsg {
    header: MachMsgHeader,
    body: MachMsgBody,
    ool_ports: MachMsgOolPortsDescriptor,
    generation: [u8; 8],
}

#[repr(C, packed(4))]
struct RecvMsg {
    header: MachMsgHeader,
    body: MachMsgBody,
    ool_ports: MachMsgOolPortsDescriptor,
    generation: [u8; 8],
    trailer: MachMsgTrailer,
}

const _: () = assert!(size_of::<MachMsgHeader>() == 24);
const _: () = assert!(size_of::<MachMsgBody>() == 4);
const _: () = assert!(size_of::<MachMsgOolPortsDescriptor>() == 16);
const _: () = assert!(size_of::<SendMsg>() == 52);
const _: () = assert!(size_of::<RecvMsg>() == 60);

unsafe extern "C" {
    static mach_task_self_: MachPort;

    fn mach_port_allocate(task: MachPort, right: u32, name: *mut MachPort) -> KernReturn;
    fn mach_port_insert_right(task: MachPort, name: MachPort, poly: MachPort, poly_poly: u32) -> KernReturn;
    fn mach_port_deallocate(task: MachPort, name: MachPort) -> KernReturn;
    fn mach_port_mod_refs(task: MachPort, name: MachPort, right: u32, delta: i32) -> KernReturn;
    fn mach_port_set_attributes(
        task: MachPort,
        name: MachPort,
        flavor: i32,
        port_info: *const i32,
        port_info_cnt: MachMsgTypeNumber,
    ) -> KernReturn;

    fn mach_ports_register(
        target_task: MachPort,
        init_port_set: *const MachPort,
        init_port_set_cnt: MachMsgTypeNumber,
    ) -> KernReturn;
    fn mach_ports_lookup(
        target_task: MachPort,
        init_port_set: *mut *mut MachPort,
        init_port_set_cnt: *mut MachMsgTypeNumber,
    ) -> KernReturn;
    fn vm_deallocate(target_task: MachPort, address: VmAddress, size: VmSize) -> KernReturn;

    fn mach_msg(
        msg: *mut MachMsgHeader,
        option: MachMsgOption,
        send_size: MachMsgSize,
        rcv_size: MachMsgSize,
        rcv_name: MachPort,
        timeout: MachMsgTimeout,
        notify: MachPort,
    ) -> KernReturn;
    fn mach_msg_destroy(msg: *mut MachMsgHeader);
}

fn self_task() -> MachPort {
    // SAFETY: `mach_task_self_` is initialized by libSystem before `main`.
    unsafe { mach_task_self_ }
}

fn mach_err(what: &str, kr: KernReturn) -> io::Error {
    io::Error::other(format!("{what} failed (kern_return {kr:#x})"))
}

/// Serializes temporarily placing a send right into `itk_registered` across
/// `Command::spawn` so concurrent spawns in the same process (such as parallel
/// tests) never step on one another's slot.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// Owns a single Mach port send right and deallocates it on drop.
#[derive(Debug)]
pub struct SendRight(MachPort);

impl SendRight {
    /// Takes ownership of `port`, a live Mach send right created in this task.
    /// Returns `None` if `port` is null or dead.
    ///
    /// # Safety
    /// If `port` is neither `MACH_PORT_NULL` nor `MACH_PORT_DEAD`, the caller
    /// must transfer ownership of one send-right user reference to `SendRight`,
    /// which will release it with `mach_port_deallocate` on drop.
    pub unsafe fn from_raw(port: u32) -> Option<Self> {
        (port != MACH_PORT_NULL && port != MACH_PORT_DEAD).then_some(Self(port))
    }

    /// The raw Mach port name, still owned by `self`.
    pub fn as_raw(&self) -> u32 {
        self.0
    }
}

impl Drop for SendRight {
    fn drop(&mut self) {
        // SAFETY: `self` owns one send-right user reference to `self.0`.
        let _ = unsafe { mach_port_deallocate(self_task(), self.0) };
    }
}

/// The editor's end of a private Mach channel (a receive right).
#[derive(Debug)]
pub struct Receiver(MachPort);

impl Drop for Receiver {
    fn drop(&mut self) {
        // SAFETY: `self` owns the receive right for `self.0`. Destroying it
        // also drops any queued messages and their in-flight port rights.
        let _ = unsafe { mach_port_mod_refs(self_task(), self.0, MACH_PORT_RIGHT_RECEIVE, -1) };
    }
}

/// The stage's end of a private Mach channel (a send right to the editor's
/// [`Receiver`]).
#[derive(Debug)]
pub struct Sender(SendRight);

/// Allocates a private Mach receive port for one stage session.
pub fn channel() -> io::Result<Receiver> {
    let task = self_task();
    let mut port = MACH_PORT_NULL;
    // SAFETY: `port` is a valid out-pointer; `task` is our task port.
    let kr = unsafe { mach_port_allocate(task, MACH_PORT_RIGHT_RECEIVE, &mut port) };
    if kr != KERN_SUCCESS {
        return Err(mach_err("mach_port_allocate", kr));
    }
    let receiver = Receiver(port);
    let limits = MachPortLimits { mpl_qlimit: QUEUE_LIMIT };
    // SAFETY: `receiver.0` is our live receive right, and `limits` matches
    // `MACH_PORT_LIMITS_INFO` / `MACH_PORT_LIMITS_INFO_COUNT`.
    let kr = unsafe {
        mach_port_set_attributes(
            task,
            receiver.0,
            MACH_PORT_LIMITS_INFO,
            (&raw const limits).cast::<i32>(),
            MACH_PORT_LIMITS_INFO_COUNT,
        )
    };
    if kr != KERN_SUCCESS {
        return Err(mach_err("mach_port_set_attributes", kr));
    }
    Ok(receiver)
}

/// Reads the current task's `itk_registered` array and frees the VM buffer.
/// Every non-null entry in the returned vector carries a new send-right user
/// reference that the caller must deallocate (or transfer).
fn lookup_registered() -> io::Result<Vec<MachPort>> {
    let task = self_task();
    let mut ptr: *mut MachPort = std::ptr::null_mut();
    let mut count: MachMsgTypeNumber = 0;
    // SAFETY: `ptr` and `count` are valid out-pointers.
    let kr = unsafe { mach_ports_lookup(task, &mut ptr, &mut count) };
    if kr != KERN_SUCCESS {
        return Err(mach_err("mach_ports_lookup", kr));
    }
    let ports = if !ptr.is_null() && count > 0 {
        // SAFETY: `mach_ports_lookup` returned `count` `MachPort` entries in a
        // VM-allocated buffer at `ptr`.
        let slice = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
        let vec = slice.to_vec();
        // SAFETY: `ptr` was VM-allocated by `mach_ports_lookup` with size
        // `count * size_of::<MachPort>()`.
        let _ = unsafe { vm_deallocate(task, ptr as VmAddress, count as usize * size_of::<MachPort>()) };
        vec
    } else {
        Vec::new()
    };
    Ok(ports)
}

fn deallocate_all(ports: &[MachPort]) {
    let task = self_task();
    for &p in ports {
        if p != MACH_PORT_NULL {
            // SAFETY: each non-null port in `ports` carries one user reference
            // owned by the caller.
            let _ = unsafe { mach_port_deallocate(task, p) };
        }
    }
}

/// Why [`Receiver::spawn_child`] failed.
#[derive(Debug)]
pub enum SpawnError {
    /// Failed to set up the Mach rendezvous before spawning; `command` was not
    /// modified and the caller may fall back to `command.spawn()`.
    Mach(io::Error),
    /// `command.spawn()` itself failed.
    Spawn(io::Error),
}

impl Receiver {
    /// Hands the child spawned by `command` a send right to `self` via a free
    /// `mach_ports_register` slot, adds `--share-frames` and [`SLOT_ENV`] to
    /// `command`, spawns it, and restores this process's registered ports
    /// before returning.
    pub fn spawn_child(&self, command: &mut Command) -> Result<Child, SpawnError> {
        let task = self_task();
        // SAFETY: `self.0` is our live receive right; inserting `MAKE_SEND`
        // creates one send-right user reference to it.
        let kr = unsafe { mach_port_insert_right(task, self.0, self.0, MACH_MSG_TYPE_MAKE_SEND) };
        if kr != KERN_SUCCESS {
            return Err(SpawnError::Mach(mach_err("mach_port_insert_right", kr)));
        }
        // Dropping `send_right` calls `mach_port_deallocate`, releasing our
        // send-right reference while keeping `self.0`'s receive right intact.
        let send_right = SendRight(self.0);

        let _lock = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = lookup_registered().map_err(SpawnError::Mach)?;

        // Pick a free slot from the back so we stay away from slot 0 (which
        // macOS / libxpc uses).
        let (slot, registered) = if let Some(i) = (0..saved.len()).rev().find(|&i| saved[i] == MACH_PORT_NULL)
        {
            let mut reg = saved.clone();
            reg[i] = send_right.as_raw();
            (i, reg)
        } else if saved.len() < TASK_PORT_REGISTER_MAX {
            let i = saved.len();
            let mut reg = saved.clone();
            reg.push(send_right.as_raw());
            (i, reg)
        } else {
            deallocate_all(&saved);
            return Err(SpawnError::Mach(io::Error::other("no free Mach registered port slot")));
        };

        struct Restore {
            saved: Vec<MachPort>,
            restore_registered: bool,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                if self.restore_registered {
                    let ptr = if self.saved.is_empty() { std::ptr::null() } else { self.saved.as_ptr() };
                    // SAFETY: `saved` holds valid send rights (or null) from
                    // `lookup_registered`.
                    let _ = unsafe { mach_ports_register(self_task(), ptr, self.saved.len() as u32) };
                }
                deallocate_all(&self.saved);
            }
        }
        let mut restore = Restore { saved, restore_registered: false };

        // SAFETY: `registered` contains only valid send rights (or null), and
        // `registered.len() <= TASK_PORT_REGISTER_MAX`.
        let kr = unsafe { mach_ports_register(task, registered.as_ptr(), registered.len() as u32) };
        if kr != KERN_SUCCESS {
            return Err(SpawnError::Mach(mach_err("mach_ports_register", kr)));
        }
        restore.restore_registered = true;

        command.arg("--share-frames").env(SLOT_ENV, slot.to_string());
        let child = command.spawn().map_err(SpawnError::Spawn);
        drop(restore);
        drop(send_right);
        child
    }

    /// Takes `generation`'s port rights, which must be `count`. Those of older
    /// generations, which nobody took, are deallocated and skipped.
    pub fn receive(&self, generation: u64, count: usize) -> io::Result<Vec<SendRight>> {
        loop {
            let (mark, ports) = self.next()?;
            if mark == Some(generation) && ports.len() == count {
                return Ok(ports);
            }
            // Dropping `ports` deallocates every received send right.
            if mark.is_none_or(|mark| mark >= generation) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "not the textures that were announced",
                ));
            }
        }
    }

    /// Receives one message, returning `(Some(generation), ports)` if it had
    /// the expected shape, or `(None, Vec::new())` if it was malformed.
    fn next(&self) -> io::Result<(Option<u64>, Vec<SendRight>)> {
        let mut msg = MaybeUninit::<RecvMsg>::zeroed();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let timeout_ms = left.as_millis().clamp(1, u32::MAX as u128) as MachMsgTimeout;
            // SAFETY: `msg` has `size_of::<RecvMsg>()` bytes of writable
            // storage and `self.0` is our live receive right.
            let kr = unsafe {
                mach_msg(
                    msg.as_mut_ptr().cast::<MachMsgHeader>(),
                    MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                    0,
                    size_of::<RecvMsg>() as MachMsgSize,
                    self.0,
                    timeout_ms,
                    MACH_PORT_NULL,
                )
            };
            match kr {
                KERN_SUCCESS => break,
                MACH_RCV_INTERRUPTED if Instant::now() < deadline => continue,
                MACH_RCV_TIMED_OUT | MACH_RCV_INTERRUPTED => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "timed out waiting for shared textures",
                    ));
                }
                MACH_RCV_TOO_LARGE => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "shared texture message was too large",
                    ));
                }
                other => return Err(mach_err("mach_msg receive", other)),
            }
        }

        // SAFETY: `mach_msg` returned `KERN_SUCCESS`, populating the header
        // and any body/descriptor bytes within `msg`.
        let mut msg = unsafe { msg.assume_init() };
        let header = msg.header;
        let complex = (header.msgh_bits & MACH_MSGH_BITS_COMPLEX) != 0;
        let expected_size = size_of::<SendMsg>() as MachMsgSize;
        if !complex
            || header.msgh_id != MSG_ID
            || header.msgh_size != expected_size
            || msg.body.msgh_descriptor_count != 1
            || msg.ool_ports.type_ != MACH_MSG_OOL_PORTS_DESCRIPTOR
        {
            // SAFETY: `msg` is a freshly received Mach message; destroying it
            // frees any unexpected kernel rights or OOL regions.
            unsafe { mach_msg_destroy((&raw mut msg).cast::<MachMsgHeader>()) };
            return Ok((None, Vec::new()));
        }

        let ool = msg.ool_ports;
        let count = ool.count as usize;
        let addr = ool.address.cast::<MachPort>();
        let mut ports = Vec::with_capacity(count);
        let mut valid = true;
        if count > 0 {
            if addr.is_null() {
                valid = false;
            } else {
                // SAFETY: the kernel populated `count` `MachPort` names in a
                // VM-allocated array at `addr`.
                let raw = unsafe { std::slice::from_raw_parts(addr, count) };
                for &p in raw {
                    if p == MACH_PORT_NULL {
                        valid = false;
                    } else if p == MACH_PORT_DEAD {
                        // SAFETY: release the dead-name user reference.
                        let _ = unsafe { mach_port_deallocate(self_task(), p) };
                        valid = false;
                    } else {
                        ports.push(SendRight(p));
                    }
                }
                // SAFETY: `addr` was VM-allocated by the kernel for this OOL
                // ports descriptor with `count * size_of::<MachPort>()` bytes.
                let _ =
                    unsafe { vm_deallocate(self_task(), addr as VmAddress, count * size_of::<MachPort>()) };
            }
        }
        if !valid {
            return Ok((None, Vec::new()));
        }
        Ok((Some(u64::from_le_bytes(msg.generation)), ports))
    }
}

/// Takes the send right handed to this stage process by [`Receiver::spawn_child`]
/// and clears that slot from `itk_registered` (leaving macOS's own slots
/// untouched) so no grandchild inherits it.
pub fn take_inherited() -> io::Result<Sender> {
    let slot_str = std::env::var(SLOT_ENV)
        .map_err(|_| io::Error::new(io::ErrorKind::NotFound, format!("{SLOT_ENV} is not set")))?;
    let slot: usize = slot_str
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("bad {SLOT_ENV}: {slot_str:?}")))?;

    let mut ports = lookup_registered()?;
    let Some(&raw) = ports.get(slot) else {
        deallocate_all(&ports);
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Mach registered port slot {slot} out of range ({})", ports.len()),
        ));
    };
    if raw == MACH_PORT_NULL || raw == MACH_PORT_DEAD {
        deallocate_all(&ports);
        return Err(io::Error::new(io::ErrorKind::NotFound, "no inherited Mach port in slot"));
    }

    // Clear only our slot so macOS's own registered ports stay intact, and
    // drop the extra send-right refs that `mach_ports_lookup` returned for the
    // other slots.
    ports[slot] = MACH_PORT_NULL;
    // SAFETY: `ports` contains only valid send rights (or null) from
    // `lookup_registered`.
    let _ = unsafe { mach_ports_register(self_task(), ports.as_ptr(), ports.len() as u32) };
    deallocate_all(&ports);

    Ok(Sender(SendRight(raw)))
}

impl Sender {
    /// Sends copies of `ports`, marked as `generation`'s.
    ///
    /// Uses `MACH_MSG_TYPE_COPY_SEND`, so the caller's [`SendRight`]s remain
    /// owned by the caller on both success and failure (avoiding Mach
    /// pseudo-receive ambiguity) and may be dropped immediately after.
    pub fn send(&self, generation: u64, ports: &[SendRight]) -> io::Result<()> {
        if ports.len() > MAX_PORTS {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many ports"));
        }
        let mut raw = [MACH_PORT_NULL; MAX_PORTS];
        for (dst, src) in raw.iter_mut().zip(ports) {
            *dst = src.as_raw();
        }
        let mut msg = SendMsg {
            header: MachMsgHeader {
                msgh_bits: MACH_MSGH_BITS_COMPLEX | u32::from(MACH_MSG_TYPE_COPY_SEND),
                msgh_size: size_of::<SendMsg>() as MachMsgSize,
                msgh_remote_port: self.0.as_raw(),
                msgh_local_port: MACH_PORT_NULL,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: MSG_ID,
            },
            body: MachMsgBody { msgh_descriptor_count: 1 },
            ool_ports: MachMsgOolPortsDescriptor {
                address: if ports.is_empty() { std::ptr::null() } else { raw.as_ptr().cast::<c_void>() },
                deallocate: 0,
                copy: MACH_MSG_PHYSICAL_COPY,
                disposition: MACH_MSG_TYPE_COPY_SEND,
                type_: MACH_MSG_OOL_PORTS_DESCRIPTOR,
                count: ports.len() as MachMsgSize,
            },
            generation: generation.to_le_bytes(),
        };

        let deadline = Instant::now() + SEND_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let timeout_ms = left.as_millis().clamp(1, u32::MAX as u128) as MachMsgTimeout;
            // SAFETY: `msg` is a valid complex Mach message of `SendMsg` bytes
            // pointing to `raw[..ports.len()]`, all valid send rights.
            let kr = unsafe {
                mach_msg(
                    (&raw mut msg).cast::<MachMsgHeader>(),
                    MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                    size_of::<SendMsg>() as MachMsgSize,
                    0,
                    MACH_PORT_NULL,
                    timeout_ms,
                    MACH_PORT_NULL,
                )
            };
            match kr {
                KERN_SUCCESS => return Ok(()),
                MACH_SEND_INTERRUPTED if Instant::now() < deadline => continue,
                MACH_SEND_TIMED_OUT | MACH_SEND_NO_BUFFER | MACH_SEND_INTERRUPTED => {
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "shared texture queue is full"));
                }
                MACH_SEND_INVALID_DEST => {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "editor Mach port is gone"));
                }
                other => return Err(mach_err("mach_msg send", other)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Receiver, Sender) {
        let rx = channel().unwrap();
        let kr = unsafe { mach_port_insert_right(self_task(), rx.0, rx.0, MACH_MSG_TYPE_MAKE_SEND) };
        assert_eq!(kr, KERN_SUCCESS);
        let tx = Sender(SendRight(rx.0));
        (rx, tx)
    }

    /// A receive port plus a send right to it, to test port transfer without
    /// touching IOSurface (so these unit tests run inside a sandboxed CI VM).
    fn dummy_port() -> (Receiver, SendRight) {
        let rx = channel().unwrap();
        let kr = unsafe { mach_port_insert_right(self_task(), rx.0, rx.0, MACH_MSG_TYPE_MAKE_SEND) };
        assert_eq!(kr, KERN_SUCCESS);
        let send = SendRight(rx.0);
        (rx, send)
    }

    #[test]
    fn ports_arrive_in_order_and_reference_the_same_ports() {
        let (rx, tx) = pair();
        let (a_rx, a_tx) = dummy_port();
        let (b_rx, b_tx) = dummy_port();
        tx.send(7, &[a_tx, b_tx]).unwrap();
        let got = rx.receive(7, 2).unwrap();
        assert_eq!(got.len(), 2);
        // Same kernel ports in the same order: in one task, Mach assigns the
        // existing port name to an incoming send right for the same port.
        assert_eq!(got[0].as_raw(), a_rx.0);
        assert_eq!(got[1].as_raw(), b_rx.0);
    }

    #[test]
    fn anything_but_what_was_announced_is_refused() {
        let (rx, tx) = pair();
        let (_d_rx, d_tx) = dummy_port();
        let kind = |r: io::Result<Vec<SendRight>>| r.unwrap_err().kind();

        tx.send(9, std::slice::from_ref(&d_tx)).unwrap();
        assert_eq!(kind(rx.receive(2, 1)), io::ErrorKind::InvalidData, "a later generation's");

        tx.send(2, std::slice::from_ref(&d_tx)).unwrap();
        assert_eq!(kind(rx.receive(2, 2)), io::ErrorKind::InvalidData, "too few");

        let many: Vec<_> = (0..=MAX_PORTS).map(|_| dummy_port()).collect();
        let rights: Vec<_> = many.into_iter().map(|(_, s)| s).collect();
        assert_eq!(tx.send(3, &rights).unwrap_err().kind(), io::ErrorKind::InvalidInput);

        drop(rx);
        assert_eq!(tx.send(4, std::slice::from_ref(&d_tx)).unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn ports_nobody_took_are_skipped() {
        let (rx, tx) = pair();
        let (_d_rx, d_tx) = dummy_port();
        for generation in 1..=3 {
            tx.send(generation, std::slice::from_ref(&d_tx)).unwrap();
        }
        assert_eq!(rx.receive(3, 1).unwrap().len(), 1);
    }

    #[test]
    fn a_malformed_message_is_refused() {
        let (rx, tx) = pair();
        // Send a plain (non-complex) Mach message with the wrong ID.
        let mut plain = MachMsgHeader {
            msgh_bits: u32::from(MACH_MSG_TYPE_COPY_SEND),
            msgh_size: size_of::<MachMsgHeader>() as MachMsgSize,
            msgh_remote_port: tx.0.as_raw(),
            msgh_local_port: MACH_PORT_NULL,
            msgh_voucher_port: MACH_PORT_NULL,
            msgh_id: 1,
        };
        let kr = unsafe {
            mach_msg(
                &mut plain,
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                size_of::<MachMsgHeader>() as MachMsgSize,
                0,
                MACH_PORT_NULL,
                500,
                MACH_PORT_NULL,
            )
        };
        assert_eq!(kr, KERN_SUCCESS);
        assert_eq!(rx.receive(1, 1).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// An editor that doesn't read can't hang the stage.
    #[test]
    fn sending_to_nobody_ends() {
        let (_rx, tx) = pair();
        let (_d_rx, d_tx) = dummy_port();
        let full = (0..=QUEUE_LIMIT as u64)
            .find_map(|n| tx.send(n, std::slice::from_ref(&d_tx)).err())
            .expect("the queue limit caps queued messages");
        assert_eq!(full.kind(), io::ErrorKind::WouldBlock);
    }

    /// A stage that announces textures without sending them can't hang the
    /// editor's side.
    #[test]
    fn waiting_for_ports_ends() {
        let (rx, _tx) = pair();
        assert_eq!(rx.receive(1, 1).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    /// Spawning with `spawn_child` preserves any pre-existing registered ports.
    #[test]
    fn spawn_child_preserves_registered_ports() {
        let before = lookup_registered().unwrap();
        let rx = channel().unwrap();
        let mut cmd = Command::new("/usr/bin/true");
        let mut child = rx.spawn_child(&mut cmd).unwrap();
        let _ = child.wait();
        let after = lookup_registered().unwrap();
        assert_eq!(before, after);
        deallocate_all(&before);
        deallocate_all(&after);
    }
}
