//! Passing Mach port send rights (IOSurfaces) from the stage to the tools
//! process, which the TCP link can't do.
//!
//! The tools process makes a [`channel`] (a Mach receive right) and hands a
//! send right to the stage at spawn time through a child-specific
//! `posix_spawnattr_setexceptionports_np` slot (`EXC_MASK_RPC_ALERT`), without
//! mutating the parent's task ports, without deprecated `bootstrap_register`,
//! and without a launchd plist. Only IOSurface send rights travel here, as
//! out-of-line port descriptors (`mach_msg`); `ToTools::SharedIoSurface` says
//! what they are. The stage sends them before that message, so they're waiting
//! when it's read, and the kernel keeps each in-flight IOSurface alive until
//! the editor looks it up and deallocates the port right.

use std::collections::BTreeMap;
use std::ffi::{CString, OsString, c_char, c_int, c_void};
use std::fs::File;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

/// The most ports that go in one message.
pub const MAX_PORTS: usize = 8;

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
type ExceptionMask = u32;
type ExceptionBehavior = i32;
type ThreadStateFlavor = i32;
type PosixSpawnAttr = *mut c_void;
type PosixSpawnFileActions = *mut c_void;

const KERN_SUCCESS: KernReturn = 0;
const MACH_PORT_NULL: MachPort = 0;
const MACH_PORT_DEAD: MachPort = u32::MAX;
const MACH_PORT_RIGHT_RECEIVE: u32 = 1;
const MACH_MSG_TYPE_PORT_SEND: u8 = 17;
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

// `EXC_RPC_ALERT` (9) is unused on macOS and untouched by debuggers/crash
// reporters, and `posix_spawnattr_setexceptionports_np` sets it atomically on
// the child task only.
const EXC_MASK_RPC_ALERT: ExceptionMask = 1 << 9;
const EXCEPTION_DEFAULT: ExceptionBehavior = 1;
#[cfg(target_arch = "aarch64")]
const THREAD_STATE_NONE: ThreadStateFlavor = 5;
#[cfg(target_arch = "x86_64")]
const THREAD_STATE_NONE: ThreadStateFlavor = 13;
const EXC_TYPES_CAP: usize = 32;

const WNOHANG: c_int = 1;
const SIGKILL: c_int = 9;
const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;
const ESRCH: c_int = 3;
const EINTR: c_int = 4;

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
    #[cfg(test)]
    fn mach_port_get_refs(task: MachPort, name: MachPort, right: u32, refs: *mut u32) -> KernReturn;

    fn task_get_exception_ports(
        task: MachPort,
        exception_mask: ExceptionMask,
        masks: *mut ExceptionMask,
        masks_cnt: *mut MachMsgTypeNumber,
        old_handlers: *mut MachPort,
        old_behaviors: *mut ExceptionBehavior,
        old_flavors: *mut ThreadStateFlavor,
    ) -> KernReturn;
    fn task_set_exception_ports(
        task: MachPort,
        exception_mask: ExceptionMask,
        new_port: MachPort,
        behavior: ExceptionBehavior,
        new_flavor: ThreadStateFlavor,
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

    fn posix_spawnattr_init(attr: *mut PosixSpawnAttr) -> c_int;
    fn posix_spawnattr_destroy(attr: *mut PosixSpawnAttr) -> c_int;
    fn posix_spawnattr_setexceptionports_np(
        attr: *mut PosixSpawnAttr,
        mask: ExceptionMask,
        new_port: MachPort,
        behavior: ExceptionBehavior,
        flavor: ThreadStateFlavor,
    ) -> c_int;
    fn posix_spawn_file_actions_init(actions: *mut PosixSpawnFileActions) -> c_int;
    fn posix_spawn_file_actions_destroy(actions: *mut PosixSpawnFileActions) -> c_int;
    fn posix_spawn_file_actions_adddup2(
        actions: *mut PosixSpawnFileActions,
        fd: c_int,
        new_fd: c_int,
    ) -> c_int;
    fn posix_spawn_file_actions_addclose(actions: *mut PosixSpawnFileActions, fd: c_int) -> c_int;
    fn posix_spawnp(
        pid: *mut c_int,
        file: *const c_char,
        file_actions: *const PosixSpawnFileActions,
        attrp: *const PosixSpawnAttr,
        argv: *const *const c_char,
        envp: *const *const c_char,
    ) -> c_int;

    fn pipe(fds: *mut c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
}

fn self_task() -> MachPort {
    // SAFETY: `mach_task_self_` is initialized by libSystem before `main`.
    unsafe { mach_task_self_ }
}

fn mach_err(what: &str, kr: KernReturn) -> io::Error {
    io::Error::other(format!("{what} failed (kern_return {kr:#x})"))
}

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

/// A child process spawned by [`Receiver::spawn_child`] with a child-specific
/// Mach send right.
pub struct Child {
    pid: c_int,
    stderr: Option<File>,
    status: Option<ExitStatus>,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.pid as u32
    }

    pub fn take_stderr(&mut self) -> Option<File> {
        self.stderr.take()
    }

    pub fn kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        // SAFETY: `self.pid` has not been reaped yet.
        let rc = unsafe { kill(self.pid, SIGKILL) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ESRCH) { Ok(()) } else { Err(err) }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status {
            return Ok(Some(status));
        }
        let mut raw: c_int = 0;
        // SAFETY: `self.pid` is our unreaped child process.
        let rc = unsafe { waitpid(self.pid, &mut raw, WNOHANG) };
        if rc == 0 {
            return Ok(None);
        }
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        let status = ExitStatus::from_raw(raw);
        self.status = Some(status);
        Ok(Some(status))
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status {
            return Ok(status);
        }
        let mut raw: c_int = 0;
        loop {
            // SAFETY: `self.pid` is our unreaped child process.
            let rc = unsafe { waitpid(self.pid, &mut raw, 0) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(EINTR) {
                    continue;
                }
                return Err(err);
            }
            let status = ExitStatus::from_raw(raw);
            self.status = Some(status);
            return Ok(status);
        }
    }
}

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

/// Why [`Receiver::spawn_child`] failed.
#[derive(Debug)]
pub enum SpawnError {
    /// Failed to set up the Mach rendezvous before spawning; the caller may
    /// fall back to `command.spawn()`.
    Mach(io::Error),
    /// Spawning the executable itself failed.
    Spawn(io::Error),
}

struct SpawnAttr(PosixSpawnAttr);

impl SpawnAttr {
    fn new() -> io::Result<Self> {
        let mut raw: PosixSpawnAttr = std::ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer for `posix_spawnattr_init`.
        let rc = unsafe { posix_spawnattr_init(&mut raw) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        Ok(Self(raw))
    }
}

impl Drop for SpawnAttr {
    fn drop(&mut self) {
        // SAFETY: `self.0` was initialized by `posix_spawnattr_init`.
        let _ = unsafe { posix_spawnattr_destroy(&mut self.0) };
    }
}

struct SpawnFileActions(PosixSpawnFileActions);

impl SpawnFileActions {
    fn new() -> io::Result<Self> {
        let mut raw: PosixSpawnFileActions = std::ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer for `posix_spawn_file_actions_init`.
        let rc = unsafe { posix_spawn_file_actions_init(&mut raw) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        Ok(Self(raw))
    }
}

impl Drop for SpawnFileActions {
    fn drop(&mut self) {
        // SAFETY: `self.0` was initialized by `posix_spawn_file_actions_init`.
        let _ = unsafe { posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

fn cstring_from_os(s: &std::ffi::OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL byte"))
}

fn make_cloexec_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1 as c_int; 2];
    // SAFETY: `fds` points to 2 writable `c_int`s.
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `pipe` just returned two fresh open file descriptors.
    let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    for fd in [&read_fd, &write_fd] {
        // SAFETY: `fd` is a valid open file descriptor.
        if unsafe { fcntl(fd.as_raw_fd(), F_SETFD, FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((read_fd, write_fd))
}

impl Receiver {
    /// Spawns `command` (appending `--share-frames`) with a child-specific
    /// Mach send right to `self` attached via
    /// `posix_spawnattr_setexceptionports_np(EXC_MASK_RPC_ALERT)`.
    ///
    /// Never mutates the parent process's task ports, so concurrent spawns in
    /// other threads never inherit the send right. If `pipe_stderr` is true,
    /// the child's stderr is piped and available via [`Child::take_stderr`].
    pub fn spawn_child(&self, command: &Command, pipe_stderr: bool) -> Result<Child, SpawnError> {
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

        let mut attr = SpawnAttr::new().map_err(SpawnError::Mach)?;
        // SAFETY: `attr.0` is initialized and `send_right` is a live send right.
        let rc = unsafe {
            posix_spawnattr_setexceptionports_np(
                &mut attr.0,
                EXC_MASK_RPC_ALERT,
                send_right.as_raw(),
                EXCEPTION_DEFAULT,
                THREAD_STATE_NONE,
            )
        };
        if rc != 0 {
            return Err(SpawnError::Mach(io::Error::from_raw_os_error(rc)));
        }

        let program = cstring_from_os(command.get_program()).map_err(SpawnError::Spawn)?;
        let mut argv_storage = Vec::new();
        argv_storage.push(program.clone());
        for arg in command.get_args() {
            argv_storage.push(cstring_from_os(arg).map_err(SpawnError::Spawn)?);
        }
        argv_storage.push(CString::new("--share-frames").unwrap());
        let mut argv_ptrs: Vec<*const c_char> = argv_storage.iter().map(|s| s.as_ptr()).collect();
        argv_ptrs.push(std::ptr::null());

        let mut env_map: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
        for (k, v) in command.get_envs() {
            match v {
                Some(val) => {
                    env_map.insert(k.to_os_string(), val.to_os_string());
                }
                None => {
                    env_map.remove(k);
                }
            }
        }
        let mut envp_storage = Vec::with_capacity(env_map.len());
        for (k, v) in env_map {
            let mut bytes = Vec::with_capacity(k.len() + 1 + v.len());
            bytes.extend_from_slice(k.as_bytes());
            bytes.push(b'=');
            bytes.extend_from_slice(v.as_bytes());
            let entry = CString::new(bytes)
                .map_err(|_| SpawnError::Spawn(io::Error::new(io::ErrorKind::InvalidInput, "NUL in env")))?;
            envp_storage.push(entry);
        }
        let mut envp_ptrs: Vec<*const c_char> = envp_storage.iter().map(|s| s.as_ptr()).collect();
        envp_ptrs.push(std::ptr::null());

        let mut actions = SpawnFileActions::new().map_err(SpawnError::Spawn)?;
        let stderr_pipe = if pipe_stderr {
            let (read_fd, write_fd) = make_cloexec_pipe().map_err(SpawnError::Spawn)?;
            // SAFETY: `actions.0` is initialized and `read_fd`/`write_fd` are
            // valid open descriptors.
            unsafe {
                let rc = posix_spawn_file_actions_adddup2(&mut actions.0, write_fd.as_raw_fd(), 2);
                if rc != 0 {
                    return Err(SpawnError::Spawn(io::Error::from_raw_os_error(rc)));
                }
                let rc = posix_spawn_file_actions_addclose(&mut actions.0, read_fd.as_raw_fd());
                if rc != 0 {
                    return Err(SpawnError::Spawn(io::Error::from_raw_os_error(rc)));
                }
                let rc = posix_spawn_file_actions_addclose(&mut actions.0, write_fd.as_raw_fd());
                if rc != 0 {
                    return Err(SpawnError::Spawn(io::Error::from_raw_os_error(rc)));
                }
            }
            Some((read_fd, write_fd))
        } else {
            None
        };

        let mut pid: c_int = 0;
        // SAFETY: `program`, `actions.0`, `attr.0`, `argv_ptrs`, and
        // `envp_ptrs` are all valid and null-terminated for the duration of
        // `posix_spawnp`.
        let rc = unsafe {
            posix_spawnp(
                &mut pid,
                program.as_ptr(),
                &actions.0,
                &attr.0,
                argv_ptrs.as_ptr(),
                envp_ptrs.as_ptr(),
            )
        };
        drop(send_right);
        if rc != 0 {
            return Err(SpawnError::Spawn(io::Error::from_raw_os_error(rc)));
        }
        // Drop the parent's write end so reading stderr sees EOF when the child
        // exits.
        let stderr = stderr_pipe.map(|(read_fd, write_fd)| {
            drop(write_fd);
            File::from(read_fd)
        });
        Ok(Child { pid, stderr, status: None })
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
        let ool = msg.ool_ports;
        let complex = (header.msgh_bits & MACH_MSGH_BITS_COMPLEX) != 0;
        let expected_size = size_of::<SendMsg>() as MachMsgSize;
        let valid_disposition = ool.count == 0 || ool.disposition == MACH_MSG_TYPE_PORT_SEND;
        // On receive, XNU puts the destination port in `msgh_local_port` and
        // any reply port right in `msgh_remote_port`.
        if !complex
            || header.msgh_id != MSG_ID
            || header.msgh_size != expected_size
            || header.msgh_remote_port != MACH_PORT_NULL
            || header.msgh_local_port != self.0
            || header.msgh_voucher_port != MACH_PORT_NULL
            || msg.body.msgh_descriptor_count != 1
            || ool.type_ != MACH_MSG_OOL_PORTS_DESCRIPTOR
            || !valid_disposition
        {
            // SAFETY: `msg` is a freshly received Mach message; destroying it
            // frees any unexpected kernel rights (reply/voucher/receive rights)
            // and OOL regions.
            unsafe { mach_msg_destroy((&raw mut msg).cast::<MachMsgHeader>()) };
            return Ok((None, Vec::new()));
        }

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
/// and clears `EXC_MASK_RPC_ALERT` so no grandchild inherits it.
pub fn take_inherited() -> io::Result<Sender> {
    let task = self_task();
    let mut masks = [0 as ExceptionMask; EXC_TYPES_CAP];
    let mut count = EXC_TYPES_CAP as MachMsgTypeNumber;
    let mut ports = [MACH_PORT_NULL; EXC_TYPES_CAP];
    let mut behaviors = [0 as ExceptionBehavior; EXC_TYPES_CAP];
    let mut flavors = [0 as ThreadStateFlavor; EXC_TYPES_CAP];

    // SAFETY: all out-arrays have `EXC_TYPES_CAP` elements, matching `count`.
    let kr = unsafe {
        task_get_exception_ports(
            task,
            EXC_MASK_RPC_ALERT,
            masks.as_mut_ptr(),
            &mut count,
            ports.as_mut_ptr(),
            behaviors.as_mut_ptr(),
            flavors.as_mut_ptr(),
        )
    };
    if kr != KERN_SUCCESS {
        return Err(mach_err("task_get_exception_ports", kr));
    }

    // Clear the slot immediately so the task's exception table is clean and
    // no grandchild inherits the send right.
    // SAFETY: resetting `EXC_MASK_RPC_ALERT` to `MACH_PORT_NULL` is always valid.
    let _ = unsafe {
        task_set_exception_ports(
            task,
            EXC_MASK_RPC_ALERT,
            MACH_PORT_NULL,
            EXCEPTION_DEFAULT,
            THREAD_STATE_NONE,
        )
    };

    let n = (count as usize).min(EXC_TYPES_CAP);
    let mut found = None;
    for &p in &ports[..n] {
        if p == MACH_PORT_NULL {
            continue;
        }
        if found.is_none() && p != MACH_PORT_DEAD {
            found = Some(SendRight(p));
        } else {
            // SAFETY: `task_get_exception_ports` returned a send-right (or
            // dead-name) reference for each non-null entry.
            let _ = unsafe { mach_port_deallocate(task, p) };
        }
    }
    found.map(Sender).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no inherited Mach port"))
}

impl Sender {
    /// Sends copies of `ports`, marked as `generation`'s.
    ///
    /// Uses `MACH_MSG_TYPE_COPY_SEND`, so the caller's [`SendRight`]s remain
    /// owned by the caller on both success and failure. When `mach_msg` returns
    /// via a pseudo-receive (`MACH_SEND_TIMED_OUT` / `MACH_SEND_INTERRUPTED`),
    /// the pseudo-received message is destroyed with `mach_msg_destroy` so no
    /// extra send-right references or OOL buffers are leaked.
    pub fn send(&self, generation: u64, ports: &[SendRight]) -> io::Result<()> {
        if ports.len() > MAX_PORTS {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many ports"));
        }
        let mut raw = [MACH_PORT_NULL; MAX_PORTS];
        for (dst, src) in raw.iter_mut().zip(ports) {
            *dst = src.as_raw();
        }

        let deadline = Instant::now() + SEND_TIMEOUT;
        loop {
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
                MACH_SEND_INTERRUPTED => {
                    // SAFETY: `MACH_SEND_INTERRUPTED` returns the copied-in
                    // resources in `msg` via a pseudo-receive; destroy them so
                    // we don't leak extra send-right refs or the OOL buffer.
                    unsafe { mach_msg_destroy((&raw mut msg).cast::<MachMsgHeader>()) };
                    if Instant::now() < deadline {
                        continue;
                    }
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "shared texture queue is full"));
                }
                MACH_SEND_TIMED_OUT => {
                    // SAFETY: `MACH_SEND_TIMED_OUT` returns the copied-in
                    // resources in `msg` via a pseudo-receive; destroy them
                    // without disturbing the caller's original `SendRight`s.
                    unsafe { mach_msg_destroy((&raw mut msg).cast::<MachMsgHeader>()) };
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "shared texture queue is full"));
                }
                MACH_SEND_NO_BUFFER => {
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

    const MACH_PORT_RIGHT_SEND: u32 = 0;
    const MACH_MSG_TYPE_MOVE_RECEIVE: u8 = 16;
    const MACH_MSG_TYPE_MAKE_SEND_ONCE: u32 = 21;

    fn send_refs(port: MachPort) -> u32 {
        let mut refs = 0;
        let kr = unsafe { mach_port_get_refs(self_task(), port, MACH_PORT_RIGHT_SEND, &mut refs) };
        assert_eq!(kr, KERN_SUCCESS);
        refs
    }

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
        // 1. Plain (non-complex) Mach message with the wrong ID.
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

        // 2. Otherwise-matching message carrying an unexpected reply port right.
        let (reply_rx, _) = dummy_port();
        let (_d_rx, d_tx) = dummy_port();
        let raw = [d_tx.as_raw()];
        let mut with_reply = SendMsg {
            header: MachMsgHeader {
                msgh_bits: MACH_MSGH_BITS_COMPLEX
                    | u32::from(MACH_MSG_TYPE_COPY_SEND)
                    | (MACH_MSG_TYPE_MAKE_SEND_ONCE << 8),
                msgh_size: size_of::<SendMsg>() as MachMsgSize,
                msgh_remote_port: tx.0.as_raw(),
                msgh_local_port: reply_rx.0,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: MSG_ID,
            },
            body: MachMsgBody { msgh_descriptor_count: 1 },
            ool_ports: MachMsgOolPortsDescriptor {
                address: raw.as_ptr().cast::<c_void>(),
                deallocate: 0,
                copy: MACH_MSG_PHYSICAL_COPY,
                disposition: MACH_MSG_TYPE_COPY_SEND,
                type_: MACH_MSG_OOL_PORTS_DESCRIPTOR,
                count: 1,
            },
            generation: 1u64.to_le_bytes(),
        };
        let kr = unsafe {
            mach_msg(
                (&raw mut with_reply).cast::<MachMsgHeader>(),
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                size_of::<SendMsg>() as MachMsgSize,
                0,
                MACH_PORT_NULL,
                500,
                MACH_PORT_NULL,
            )
        };
        assert_eq!(kr, KERN_SUCCESS);
        assert_eq!(rx.receive(1, 1).unwrap_err().kind(), io::ErrorKind::InvalidData);

        // 3. Otherwise-matching message carrying an OOL receive right instead of send rights.
        let mut recv_only = MACH_PORT_NULL;
        assert_eq!(
            unsafe { mach_port_allocate(self_task(), MACH_PORT_RIGHT_RECEIVE, &mut recv_only) },
            KERN_SUCCESS
        );
        let raw_recv = [recv_only];
        let mut with_recv = SendMsg {
            header: MachMsgHeader {
                msgh_bits: MACH_MSGH_BITS_COMPLEX | u32::from(MACH_MSG_TYPE_COPY_SEND),
                msgh_size: size_of::<SendMsg>() as MachMsgSize,
                msgh_remote_port: tx.0.as_raw(),
                msgh_local_port: MACH_PORT_NULL,
                msgh_voucher_port: MACH_PORT_NULL,
                msgh_id: MSG_ID,
            },
            body: MachMsgBody { msgh_descriptor_count: 1 },
            ool_ports: MachMsgOolPortsDescriptor {
                address: raw_recv.as_ptr().cast::<c_void>(),
                deallocate: 0,
                copy: MACH_MSG_PHYSICAL_COPY,
                disposition: MACH_MSG_TYPE_MOVE_RECEIVE,
                type_: MACH_MSG_OOL_PORTS_DESCRIPTOR,
                count: 1,
            },
            generation: 1u64.to_le_bytes(),
        };
        let kr = unsafe {
            mach_msg(
                (&raw mut with_recv).cast::<MachMsgHeader>(),
                MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                size_of::<SendMsg>() as MachMsgSize,
                0,
                MACH_PORT_NULL,
                500,
                MACH_PORT_NULL,
            )
        };
        assert_eq!(kr, KERN_SUCCESS);
        assert_eq!(rx.receive(1, 1).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    /// An editor that doesn't read can't hang the stage, and a timed-out send
    /// cleans up its Mach pseudo-receive without leaking send-right references.
    #[test]
    fn sending_to_nobody_ends() {
        let (_rx, tx) = pair();
        let (_d_rx, d_tx) = dummy_port();
        let tx_refs_before = send_refs(tx.0.as_raw());
        let d_refs_before = send_refs(d_tx.as_raw());

        let full = (0..=QUEUE_LIMIT as u64)
            .find_map(|n| tx.send(n, std::slice::from_ref(&d_tx)).err())
            .expect("the queue limit caps queued messages");
        assert_eq!(full.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(send_refs(tx.0.as_raw()), tx_refs_before, "pseudo-receive leaked destination send right");
        assert_eq!(send_refs(d_tx.as_raw()), d_refs_before, "pseudo-receive leaked OOL send right");
    }

    /// A stage that announces textures without sending them can't hang the
    /// editor's side.
    #[test]
    fn waiting_for_ports_ends() {
        let (rx, _tx) = pair();
        assert_eq!(rx.receive(1, 1).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    /// Spawning with `spawn_child` never mutates the parent's exception ports
    /// and pipes stderr when requested.
    #[test]
    fn spawn_child_does_not_mutate_parent_ports() {
        let rx = channel().unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo hi >&2"]);
        let mut child = rx.spawn_child(&cmd, true).unwrap();
        let mut stderr = child.take_stderr().unwrap();
        let status = child.wait().unwrap();
        assert!(status.success());
        let mut out = String::new();
        io::Read::read_to_string(&mut stderr, &mut out).unwrap();
        assert_eq!(out.trim(), "hi");
        // Parent's own `EXC_MASK_RPC_ALERT` slot was never set.
        assert!(take_inherited().is_err());
    }
}
