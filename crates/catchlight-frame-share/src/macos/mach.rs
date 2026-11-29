//! Mach messages between a sender and its receivers, carrying `IOSurface`
//! ports beside the protocol's bytes. Every call is non-blocking.
//!
//! A sender checks a receive right in with the bootstrap server under the
//! address's name. A receiver connects by making a port pair: it keeps a
//! send right to one port and moves that port's receive right to the
//! listener, with a send right to the other as the reply port. Each end then
//! owns one receive right and holds the only send right to the other's, so
//! the kernel's no-senders notification on a receive right is the peer
//! leaving, much as end-of-file is on a socket.

use std::cell::Cell;
use std::ffi::{CString, c_char};
use std::io;
use std::path::{Path, PathBuf};

use crate::Unavailable;
use crate::protocol::{MAX_BUFFERS, MAX_MESSAGE, MAX_PLANES};

type Port = u32;
type KernReturn = i32;

/// The most ports one message may carry: a whole pool.
pub const MAX_HANDLES: usize = MAX_BUFFERS * MAX_PLANES;

const SERVICE_NAME: &str = "dev.catchlight.stage";

const KERN_SUCCESS: KernReturn = 0;
const PORT_NULL: Port = 0;
const PORT_RIGHT_RECEIVE: u32 = 1;

const TYPE_MOVE_RECEIVE: u32 = 16;
const TYPE_COPY_SEND: u32 = 19;
const TYPE_MAKE_SEND: u32 = 20;
const TYPE_MAKE_SEND_ONCE: u32 = 21;
const BITS_COMPLEX: u32 = 0x8000_0000;
const PORT_DESCRIPTOR: u8 = 0;

const SEND_MSG: i32 = 0x1;
const RCV_MSG: i32 = 0x2;
const SEND_TIMEOUT: i32 = 0x10;
const RCV_TIMEOUT: i32 = 0x100;
/// `MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_SENDER)`: a trailer naming
/// the sending task's effective user.
const RCV_TRAILER_SENDER: i32 = 2 << 24;

const SEND_INVALID_DEST: KernReturn = 0x1000_0003;
const SEND_TIMED_OUT: KernReturn = 0x1000_0004;
const RCV_TIMED_OUT: KernReturn = 0x1000_4003;
const RCV_TOO_LARGE: KernReturn = 0x1000_4004;

const NOTIFY_NO_SENDERS: i32 = 0o106;
const PORT_LIMITS_INFO: i32 = 1;
/// `MACH_PORT_QLIMIT_LARGE`. The default of five messages would turn away a
/// receiver that misses a few of Stage's frames.
const QUEUE_LIMIT: u32 = 1024;

const BOOTSTRAP_UNKNOWN_SERVICE: KernReturn = 1102;
/// `name_t` is 128 bytes with its NUL.
const MAX_NAME: usize = 127;

/// Message ids, so a stray message is not mistaken for one of these.
const ID_CONNECT: i32 = 0x434c_4601;
const ID_DATA: i32 = 0x434c_4602;

const HEADER: usize = 24;
const BODY: usize = 4;
const DESCRIPTOR: usize = 12;
const LENGTH: usize = 4;
/// `mach_msg_security_trailer_t`.
const TRAILER: usize = 20;
const LARGEST: usize =
    HEADER + BODY + MAX_HANDLES * DESCRIPTOR + LENGTH + MAX_MESSAGE.next_multiple_of(4);
const RECEIVE_SIZE: usize = LARGEST + TRAILER;

#[repr(C)]
struct Header {
    bits: u32,
    size: u32,
    remote: Port,
    local: Port,
    voucher: Port,
    id: i32,
}

unsafe extern "C" {
    static mach_task_self_: Port;
    static bootstrap_port: Port;

    fn mach_port_allocate(task: Port, right: u32, name: *mut Port) -> KernReturn;
    fn mach_port_deallocate(task: Port, name: Port) -> KernReturn;
    fn mach_port_insert_right(task: Port, name: Port, right: Port, kind: u32) -> KernReturn;
    fn mach_port_mod_refs(task: Port, name: Port, right: u32, delta: i32) -> KernReturn;
    fn mach_port_request_notification(
        task: Port,
        name: Port,
        id: i32,
        sync: u32,
        notify: Port,
        notify_type: u32,
        previous: *mut Port,
    ) -> KernReturn;
    fn mach_port_set_attributes(
        task: Port,
        name: Port,
        flavor: i32,
        info: *const u32,
        count: u32,
    ) -> KernReturn;
    fn mach_msg(
        message: *mut Header,
        option: i32,
        send_size: u32,
        receive_size: u32,
        receive_name: Port,
        timeout: u32,
        notify: Port,
    ) -> KernReturn;
    fn mach_msg_destroy(message: *mut Header);
    #[cfg(any(feature = "send", test))]
    fn bootstrap_check_in(bootstrap: Port, name: *const c_char, port: *mut Port) -> KernReturn;
    fn bootstrap_look_up(bootstrap: Port, name: *const c_char, port: *mut Port) -> KernReturn;
    fn bootstrap_strerror(code: KernReturn) -> *const c_char;
    fn mach_error_string(code: KernReturn) -> *const c_char;
    #[cfg(any(feature = "send", test))]
    fn geteuid() -> u32;
}

fn task() -> Port {
    // SAFETY: set once by libSystem before `main` and never written again.
    unsafe { mach_task_self_ }
}

fn kern_error(code: KernReturn) -> io::Error {
    // SAFETY: returns a static string for any code.
    let text = unsafe { std::ffi::CStr::from_ptr(mach_error_string(code)) };
    io::Error::other(format!("{} ({code:#x})", text.to_string_lossy()))
}

fn bootstrap_error(code: KernReturn) -> String {
    // SAFETY: returns a static string for any code.
    let text = unsafe { std::ffi::CStr::from_ptr(bootstrap_strerror(code)) };
    format!("{} ({code})", text.to_string_lossy())
}

fn check(code: KernReturn) -> io::Result<()> {
    if code == KERN_SUCCESS {
        Ok(())
    } else {
        Err(kern_error(code))
    }
}

/// Where a sender listens unless told otherwise: a bootstrap service of the
/// user's login session, so another user cannot look it up.
pub fn default_address() -> Result<PathBuf, Unavailable> {
    Ok(PathBuf::from(SERVICE_NAME))
}

/// The bootstrap service name an address stands for.
fn service_name(address: &Path) -> io::Result<CString> {
    let name = address.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "a service name must be UTF-8")
    })?;
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("a service name must have 1 to {MAX_NAME} bytes"),
        ));
    }
    CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in a service name"))
}

/// A send right (or the dead name one becomes), released on drop.
#[derive(Debug)]
pub struct SendRight(Port);

impl SendRight {
    /// Takes ownership of one user reference to a send right.
    ///
    /// # Safety
    ///
    /// `name` must be a send right or dead name in this task, one of whose
    /// references nothing else will release.
    #[must_use]
    pub const unsafe fn from_raw(name: Port) -> Self {
        Self(name)
    }

    /// The right's name in this task, for passing to a system call that
    /// borrows it.
    #[must_use]
    pub const fn as_raw(&self) -> Port {
        self.0
    }
}

impl Drop for SendRight {
    fn drop(&mut self) {
        if self.0 != PORT_NULL {
            // SAFETY: this value owns one reference to the right.
            unsafe { mach_port_deallocate(task(), self.0) };
        }
    }
}

/// A receive right, destroyed on drop.
#[derive(Debug)]
struct ReceiveRight(Port);

impl ReceiveRight {
    fn new() -> io::Result<Self> {
        let mut name = PORT_NULL;
        // SAFETY: a valid out-pointer.
        check(unsafe { mach_port_allocate(task(), PORT_RIGHT_RECEIVE, &raw mut name) })?;
        Ok(Self(name))
    }

    /// Room for a receiver that falls behind by more than a few messages.
    fn enlarge_queue(&self) -> io::Result<()> {
        let limit = QUEUE_LIMIT;
        // SAFETY: `mach_port_limits_t` is one `u32`, the count given.
        check(unsafe {
            mach_port_set_attributes(task(), self.0, PORT_LIMITS_INFO, &raw const limit, 1)
        })
    }

    /// Asks for a message on this port once no send right to it is left.
    fn notify_no_senders(&self) -> io::Result<()> {
        let mut previous = PORT_NULL;
        // SAFETY: a receive right this task holds; the notification is sent
        // to the port itself through a send-once right made from it.
        check(unsafe {
            mach_port_request_notification(
                task(),
                self.0,
                NOTIFY_NO_SENDERS,
                0,
                self.0,
                TYPE_MAKE_SEND_ONCE,
                &raw mut previous,
            )
        })?;
        if previous != PORT_NULL {
            // SAFETY: a send-once right the call handed back to this task.
            unsafe { mach_port_deallocate(task(), previous) };
        }
        Ok(())
    }
}

impl Drop for ReceiveRight {
    fn drop(&mut self) {
        // SAFETY: this value owns the receive right.
        unsafe { mach_port_mod_refs(task(), self.0, PORT_RIGHT_RECEIVE, -1) };
    }
}

/// A message buffer aligned for `mach_msg`.
#[repr(C, align(8))]
struct Buffer([u8; RECEIVE_SIZE]);

impl Buffer {
    const fn new() -> Self {
        Self([0; RECEIVE_SIZE])
    }

    const fn header(&mut self) -> *mut Header {
        self.0.as_mut_ptr().cast()
    }

    fn u32_at(&self, offset: usize) -> Option<u32> {
        let bytes = self.0.get(offset..offset + 4)?;
        Some(u32::from_ne_bytes(bytes.try_into().ok()?))
    }

    fn put_u32(&mut self, offset: usize, value: u32) {
        if let Some(slot) = self.0.get_mut(offset..offset + 4) {
            slot.copy_from_slice(&value.to_ne_bytes());
        }
    }

    /// Writes a port descriptor; see `mach_msg_port_descriptor_t`.
    fn put_port(&mut self, offset: usize, name: Port, disposition: u32) {
        self.put_u32(offset, name);
        self.put_u32(offset + 4, 0);
        let packed = (disposition << 16) | (u32::from(PORT_DESCRIPTOR) << 24);
        self.put_u32(offset + 8, packed);
    }

    /// Fills in a complex message header for `remote`.
    fn put_header(&mut self, size: usize, remote: (Port, u32), local: (Port, u32), id: i32) {
        self.put_u32(0, BITS_COMPLEX | remote.1 | (local.1 << 8));
        self.put_u32(4, size as u32);
        self.put_u32(8, remote.0);
        self.put_u32(12, local.0);
        self.put_u32(16, PORT_NULL);
        self.put_u32(20, id as u32);
    }

    /// Sends the `size` bytes written, without waiting.
    fn send(&mut self, size: usize) -> KernReturn {
        // SAFETY: the buffer holds a well-formed message of `size` bytes
        // whose ports this task holds with the dispositions written.
        unsafe {
            mach_msg(
                self.header(),
                SEND_MSG | SEND_TIMEOUT,
                size as u32,
                0,
                PORT_NULL,
                0,
                PORT_NULL,
            )
        }
    }

    /// Receives one message on `port` without waiting.
    fn receive(&mut self, port: Port) -> KernReturn {
        // SAFETY: the buffer has room for `RECEIVE_SIZE` bytes, trailer
        // included; a larger message is destroyed rather than written.
        unsafe {
            mach_msg(
                self.header(),
                RCV_MSG | RCV_TIMEOUT | RCV_TRAILER_SENDER,
                0,
                RECEIVE_SIZE as u32,
                port,
                0,
                PORT_NULL,
            )
        }
    }

    /// Releases every right and memory region a received message carries.
    fn destroy(&mut self) {
        // SAFETY: the buffer holds a message just received into this task.
        unsafe { mach_msg_destroy(self.header()) };
    }
}

/// A received message, its rights now owned by this value.
struct Incoming {
    id: i32,
    /// The reply port's right, if one came.
    reply: Option<SendRight>,
    /// Port descriptors' names with their dispositions as received.
    ports: Vec<(Port, u32)>,
    /// Where the inline bytes start, and how long the message is.
    data: usize,
    size: usize,
    #[cfg(any(feature = "send", test))]
    sender_uid: Option<u32>,
}

/// Takes apart a message just received into `buffer`. A message of a shape
/// this module never sends is destroyed and refused.
fn parse(buffer: &mut Buffer) -> io::Result<Incoming> {
    let (Some(bits), Some(size), Some(remote), Some(id)) = (
        buffer.u32_at(0),
        buffer.u32_at(4),
        buffer.u32_at(8),
        buffer.u32_at(20),
    ) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a message too short",
        ));
    };
    let size = size as usize;
    let id = id as i32;
    let refuse = |buffer: &mut Buffer, why: &'static str| {
        buffer.destroy();
        Err(io::Error::new(io::ErrorKind::InvalidData, why))
    };
    if !(HEADER..=LARGEST).contains(&size) {
        return refuse(buffer, "a message of the wrong size");
    }
    let mut ports = Vec::new();
    let mut data = HEADER;
    if bits & BITS_COMPLEX != 0 {
        let count = buffer.u32_at(HEADER).unwrap_or(u32::MAX) as usize;
        if count > MAX_HANDLES {
            return refuse(buffer, "a message carrying too many ports");
        }
        for slot in 0..count {
            let offset = HEADER + BODY + slot * DESCRIPTOR;
            let (Some(name), Some(packed)) = (buffer.u32_at(offset), buffer.u32_at(offset + 8))
            else {
                return refuse(buffer, "a message too short for its ports");
            };
            if (packed >> 24) as u8 != PORT_DESCRIPTOR {
                return refuse(buffer, "a message carrying something other than ports");
            }
            ports.push((name, (packed >> 16) & 0xff));
        }
        data = HEADER + BODY + count * DESCRIPTOR;
    }
    if data > size {
        return refuse(buffer, "a message too short for its ports");
    }
    let reply = (remote != PORT_NULL)
        // SAFETY: the kernel moved a send or send-once right under this
        // name into the task with the message; nothing else knows of it.
        .then(|| unsafe { SendRight::from_raw(remote) });
    // The trailer's type and size, then a sequence number, then the
    // security token, whose first word is the sender's effective user.
    #[cfg(any(feature = "send", test))]
    let sender_uid = buffer.u32_at(size + 12);
    Ok(Incoming {
        id,
        reply,
        ports,
        data,
        size,
        #[cfg(any(feature = "send", test))]
        sender_uid,
    })
}

#[cfg(any(feature = "send", test))]
#[derive(Debug)]
pub struct Listener {
    port: ReceiveRight,
    path: PathBuf,
}

#[cfg(any(feature = "send", test))]
impl Listener {
    /// Checks in as the bootstrap service named by `path`. While another
    /// process holds the name, it is refused.
    pub fn bind(path: &Path) -> Result<Self, Unavailable> {
        let name = service_name(path).map_err(|error| {
            Unavailable::new(format!(
                "{} cannot be a service name: {error}",
                path.display()
            ))
        })?;
        let mut port = PORT_NULL;
        // SAFETY: a NUL-terminated name and a valid out-pointer.
        let code = unsafe { bootstrap_check_in(bootstrap_port, name.as_ptr(), &raw mut port) };
        if code != KERN_SUCCESS {
            let mut existing = PORT_NULL;
            // SAFETY: as above.
            let found =
                unsafe { bootstrap_look_up(bootstrap_port, name.as_ptr(), &raw mut existing) };
            if found == KERN_SUCCESS {
                // SAFETY: the lookup handed this task a send right.
                drop(unsafe { SendRight::from_raw(existing) });
                return Err(Unavailable::new(
                    "another Catchlight Stage is already running and sending to OBS",
                ));
            }
            return Err(Unavailable::new(format!(
                "could not listen as {}: {}",
                path.display(),
                bootstrap_error(code)
            )));
        }
        let port = ReceiveRight(port);
        port.enlarge_queue().map_err(|error| {
            Unavailable::new(format!("could not listen as {}: {error}", path.display()))
        })?;
        Ok(Self {
            port,
            path: path.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A waiting connection from a process of this user, if there is one.
    pub fn accept(&self) -> io::Result<Option<Connection>> {
        let mut buffer = Box::new(Buffer::new());
        loop {
            match buffer.receive(self.port.0) {
                KERN_SUCCESS => {}
                RCV_TIMED_OUT => return Ok(None),
                RCV_TOO_LARGE => continue,
                code => return Err(kern_error(code)),
            }
            let Ok(incoming) = parse(&mut buffer) else {
                continue;
            };
            // Owning every right first means a refused request leaks none.
            let mut ports: Vec<Owned> = incoming
                .ports
                .iter()
                .map(|&port| Owned::new(port))
                .collect();
            // SAFETY: no preconditions.
            let ours = incoming.sender_uid == Some(unsafe { geteuid() });
            if incoming.id != ID_CONNECT || !ours || ports.len() != 1 {
                continue;
            }
            let (Some(reply), Some(Owned::Receive(port))) = (incoming.reply, ports.pop()) else {
                continue;
            };
            port.enlarge_queue()?;
            port.notify_no_senders()?;
            return Ok(Some(Connection {
                port,
                peer: reply,
                closed: Cell::new(false),
            }));
        }
    }
}

/// A right that came in a message, released unless claimed.
enum Owned {
    Send(SendRight),
    Receive(
        #[cfg_attr(
            not(any(feature = "send", test)),
            allow(dead_code, reason = "a receiver only holds one to destroy it")
        )]
        ReceiveRight,
    ),
}

impl Owned {
    const fn new((name, disposition): (Port, u32)) -> Self {
        if disposition == TYPE_MOVE_RECEIVE {
            Self::Receive(ReceiveRight(name))
        } else {
            // SAFETY: every other port descriptor arrives as a send or
            // send-once right (or null or dead), each released by one
            // deallocation.
            Self::Send(unsafe { SendRight::from_raw(name) })
        }
    }
}

/// What one non-blocking receive found.
#[derive(Debug)]
pub enum Received {
    /// A message of this many bytes, with any ports it carried.
    Message(usize, Vec<SendRight>),
    Nothing,
    Closed,
}

#[derive(Debug)]
pub struct Connection {
    port: ReceiveRight,
    peer: SendRight,
    /// The peer's leaving has been seen; it is only reported once by the
    /// kernel.
    closed: Cell<bool>,
}

impl Connection {
    /// Connects to the listener named `path` without waiting.
    pub fn connect(path: &Path) -> io::Result<Self> {
        let name = service_name(path)?;
        let mut listener = PORT_NULL;
        // SAFETY: a NUL-terminated name and a valid out-pointer.
        match unsafe { bootstrap_look_up(bootstrap_port, name.as_ptr(), &raw mut listener) } {
            KERN_SUCCESS => {}
            BOOTSTRAP_UNKNOWN_SERVICE => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("nothing is listening as {}", path.display()),
                ));
            }
            code => {
                return Err(io::Error::other(format!(
                    "could not look up {}: {}",
                    path.display(),
                    bootstrap_error(code)
                )));
            }
        }
        // SAFETY: the lookup handed this task a send right.
        let listener = unsafe { SendRight::from_raw(listener) };
        let own = ReceiveRight::new()?;
        own.enlarge_queue()?;
        let theirs = ReceiveRight::new()?;
        theirs.enlarge_queue()?;
        // SAFETY: makes a send right from a receive right this task holds.
        check(unsafe { mach_port_insert_right(task(), theirs.0, theirs.0, TYPE_MAKE_SEND) })?;
        // SAFETY: the right just inserted, owned from here on.
        let peer = unsafe { SendRight::from_raw(theirs.0) };

        let mut buffer = Box::new(Buffer::new());
        let size = HEADER + BODY + DESCRIPTOR;
        buffer.put_header(
            size,
            (listener.as_raw(), TYPE_COPY_SEND),
            (own.0, TYPE_MAKE_SEND),
            ID_CONNECT,
        );
        buffer.put_u32(HEADER, 1);
        buffer.put_port(HEADER + BODY, theirs.0, TYPE_MOVE_RECEIVE);
        match buffer.send(size) {
            KERN_SUCCESS => {}
            SEND_TIMED_OUT => {
                // The kernel handed every right back; destroying the
                // message releases them, the moved receive right included.
                buffer.destroy();
                std::mem::forget(theirs);
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "the sender has too many connections waiting",
                ));
            }
            code => return Err(kern_error(code)),
        }
        // The receive right went with the message.
        std::mem::forget(theirs);
        // Asked only now, while the one send right is in the listener's
        // queue or the sender's hands, so it fires when the sender is gone.
        own.notify_no_senders()?;
        Ok(Self {
            port: own,
            peer,
            closed: Cell::new(false),
        })
    }

    /// Sends one message. A peer that has stopped reading long enough to
    /// fill its queue gets `WouldBlock`; one that has gone, `BrokenPipe`.
    pub fn send(&self, bytes: &[u8], handles: &[&SendRight]) -> io::Result<()> {
        if handles.len() > MAX_HANDLES || bytes.len() > MAX_MESSAGE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a message too large for the protocol",
            ));
        }
        let mut buffer = Box::new(Buffer::new());
        let data = HEADER + BODY + handles.len() * DESCRIPTOR;
        let size = data + LENGTH + bytes.len().next_multiple_of(4);
        buffer.put_header(
            size,
            (self.peer.as_raw(), TYPE_COPY_SEND),
            (PORT_NULL, 0),
            ID_DATA,
        );
        buffer.put_u32(HEADER, handles.len() as u32);
        for (slot, handle) in handles.iter().enumerate() {
            buffer.put_port(
                HEADER + BODY + slot * DESCRIPTOR,
                handle.as_raw(),
                TYPE_COPY_SEND,
            );
        }
        buffer.put_u32(data, bytes.len() as u32);
        if let Some(slot) = buffer.0.get_mut(data + LENGTH..data + LENGTH + bytes.len()) {
            slot.copy_from_slice(bytes);
        }
        match buffer.send(size) {
            KERN_SUCCESS => Ok(()),
            SEND_TIMED_OUT => {
                // The kernel handed the copied rights back as extra
                // references; destroying the message releases them.
                buffer.destroy();
                Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "the peer is not reading",
                ))
            }
            SEND_INVALID_DEST => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the peer has gone",
            )),
            code => Err(kern_error(code)),
        }
    }

    /// Receives one message into `bytes` without waiting. A message of a
    /// shape this module never sends is an error.
    pub fn receive(&self, bytes: &mut [u8; MAX_MESSAGE]) -> io::Result<Received> {
        if self.closed.get() {
            return Ok(Received::Closed);
        }
        let mut buffer = Box::new(Buffer::new());
        match buffer.receive(self.port.0) {
            KERN_SUCCESS => {}
            RCV_TIMED_OUT => return Ok(Received::Nothing),
            RCV_TOO_LARGE => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a message too long for the protocol",
                ));
            }
            code => return Err(kern_error(code)),
        }
        let incoming = parse(&mut buffer)?;
        let ports: Vec<Owned> = incoming
            .ports
            .iter()
            .map(|&port| Owned::new(port))
            .collect();
        drop(incoming.reply);
        if incoming.id == NOTIFY_NO_SENDERS {
            self.closed.set(true);
            return Ok(Received::Closed);
        }
        let mut handles = Vec::with_capacity(ports.len());
        for port in ports {
            match port {
                Owned::Send(right) => handles.push(right),
                Owned::Receive(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a message carrying a receive right",
                    ));
                }
            }
        }
        if incoming.id != ID_DATA {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a message this protocol does not send",
            ));
        }
        let length = buffer.u32_at(incoming.data).unwrap_or(u32::MAX) as usize;
        let start = incoming.data + LENGTH;
        let body = buffer
            .0
            .get(start..start + length)
            .filter(|_| start + length <= incoming.size && length <= MAX_MESSAGE)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a message too long for the protocol",
                )
            })?;
        bytes
            .get_mut(..length)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a message too long"))?
            .copy_from_slice(body);
        Ok(Received::Message(length, handles))
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    unsafe extern "C" {
        fn mach_port_get_refs(task: Port, name: Port, right: u32, refs: *mut u32) -> KernReturn;
    }

    /// A service name no other test or process uses.
    pub fn unique_address() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        PathBuf::from(format!(
            "dev.catchlight.test.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    /// A send right to a fresh port this test owns the receive right of.
    fn port() -> (ReceiveRight, SendRight) {
        let receive = ReceiveRight::new().unwrap();
        // SAFETY: a receive right this task holds.
        check(unsafe { mach_port_insert_right(task(), receive.0, receive.0, TYPE_MAKE_SEND) })
            .unwrap();
        // SAFETY: the right just made.
        let send = unsafe { SendRight::from_raw(receive.0) };
        (receive, send)
    }

    /// A send right to share in a test message.
    pub fn handle() -> SendRight {
        let (receive, send) = port();
        // Kept alive so the right stays a live send right, not a dead name.
        std::mem::forget(receive);
        send
    }

    fn send_refs(right: &SendRight) -> u32 {
        let mut refs = 0;
        // SAFETY: a valid out-pointer; `MACH_PORT_RIGHT_SEND` is 0.
        check(unsafe { mach_port_get_refs(task(), right.as_raw(), 0, &raw mut refs) }).unwrap();
        refs
    }

    #[test]
    fn a_live_sender_keeps_its_name_and_a_dropped_one_frees_it() {
        let address = unique_address();
        let first = Listener::bind(&address).unwrap();
        let second = Listener::bind(&address).unwrap_err();
        assert!(second.to_string().contains("already running"), "{second}");
        let _client = Connection::connect(&address).unwrap();
        assert!(first.accept().unwrap().is_some());
        drop(first);
        let again = Listener::bind(&address).unwrap();
        drop(again);
    }

    #[test]
    fn nobody_listening_is_not_found() {
        let error = Connection::connect(&unique_address()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn ports_travel_with_their_message_and_nothing_waits() {
        let address = unique_address();
        let listener = Listener::bind(&address).unwrap();
        assert!(listener.accept().unwrap().is_none());
        let client = Connection::connect(&address).unwrap();
        // The client may speak before it is accepted.
        client.send(b"hello", &[]).unwrap();
        let server = listener.accept().unwrap().unwrap();
        let mut buffer = [0; MAX_MESSAGE];
        let Received::Message(length, handles) = server.receive(&mut buffer).unwrap() else {
            panic!("the hello did not arrive");
        };
        assert_eq!(&buffer[..length], b"hello");
        assert!(handles.is_empty());
        assert!(matches!(
            server.receive(&mut buffer).unwrap(),
            Received::Nothing
        ));

        let (_receive, send) = port();
        server.send(b"pool", &[&send, &send]).unwrap();
        let Received::Message(length, handles) = client.receive(&mut buffer).unwrap() else {
            panic!("nothing arrived");
        };
        assert_eq!(&buffer[..length], b"pool");
        assert_eq!(handles.len(), 2);
        assert!(
            handles
                .iter()
                .all(|handle| handle.as_raw() == send.as_raw())
        );

        drop(server);
        assert!(matches!(
            client.receive(&mut buffer).unwrap(),
            Received::Closed
        ));
        assert!(matches!(
            client.receive(&mut buffer).unwrap(),
            Received::Closed
        ));
        assert_eq!(
            client.send(b"late", &[]).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }

    #[test]
    fn a_receiver_that_leaves_is_seen_to_close() {
        let address = unique_address();
        let listener = Listener::bind(&address).unwrap();
        let client = Connection::connect(&address).unwrap();
        let server = listener.accept().unwrap().unwrap();
        client.send(b"last words", &[]).unwrap();
        drop(client);
        let mut buffer = [0; MAX_MESSAGE];
        assert!(matches!(
            server.receive(&mut buffer).unwrap(),
            Received::Message(10, _)
        ));
        assert!(matches!(
            server.receive(&mut buffer).unwrap(),
            Received::Closed
        ));
    }

    #[test]
    fn a_listener_that_goes_closes_its_waiting_clients() {
        let address = unique_address();
        let listener = Listener::bind(&address).unwrap();
        let client = Connection::connect(&address).unwrap();
        drop(listener);
        let mut buffer = [0; MAX_MESSAGE];
        assert!(matches!(
            client.receive(&mut buffer).unwrap(),
            Received::Closed
        ));
    }

    #[test]
    fn a_full_queue_refuses_without_leaking_rights() {
        let address = unique_address();
        let listener = Listener::bind(&address).unwrap();
        let client = Connection::connect(&address).unwrap();
        let server = listener.accept().unwrap().unwrap();
        let (_receive, send) = port();
        let before = (send_refs(&send), send_refs(&server.peer));
        let mut sent = 0;
        let error = loop {
            match server.send(b"frame", &[&send]) {
                Ok(()) => sent += 1,
                Err(error) => break error,
            }
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(sent >= 5, "only {sent} messages fit");
        // Each queued message holds its own rights; the refused one holds
        // none.
        assert_eq!(send_refs(&send), before.0);
        assert_eq!(send_refs(&server.peer), before.1);
        let mut buffer = [0; MAX_MESSAGE];
        for _ in 0..sent {
            assert!(matches!(
                client.receive(&mut buffer).unwrap(),
                Received::Message(5, _)
            ));
        }
    }
}
