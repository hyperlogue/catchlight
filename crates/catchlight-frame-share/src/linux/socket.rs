//! The Unix-domain socket a sender listens on: one datagram per message,
//! file descriptors passed alongside with `SCM_RIGHTS`. Every call is
//! non-blocking.

use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
#[cfg(any(feature = "send", test))]
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::io::Errno;
use rustix::net::{
    self, AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
    SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketAddrUnix, SocketFlags, SocketType,
};

use crate::Unavailable;
use crate::protocol::{MAX_BUFFERS, MAX_MESSAGE, MAX_PLANES};

/// The most descriptors one message may carry: a whole pool.
pub const MAX_HANDLES: usize = MAX_BUFFERS * MAX_PLANES;

const SOCKET_NAME: &str = "catchlight-stage.sock";

/// Where a sender listens unless told otherwise: in the user's runtime
/// directory, or, without one, in a private directory under `/tmp`.
/// Not `$TMPDIR`, which differs between processes of one user (a Nix shell
/// sets its own), so Stage and OBS could look in different places.
pub fn default_address() -> Result<PathBuf, Unavailable> {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(runtime).join(SOCKET_NAME));
    }
    let uid = rustix::process::getuid().as_raw();
    let dir = PathBuf::from(format!("/tmp/catchlight-{uid}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(Unavailable::new(format!(
                "could not make {}: {error}",
                dir.display()
            )));
        }
    }
    // Someone else could have made the directory first, to listen in.
    let meta = std::fs::symlink_metadata(&dir)
        .map_err(|error| Unavailable::new(format!("could not check {}: {error}", dir.display())))?;
    if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
        return Err(Unavailable::new(format!(
            "{} is not a private directory of this user",
            dir.display()
        )));
    }
    Ok(dir.join(SOCKET_NAME))
}

fn socket() -> io::Result<OwnedFd> {
    Ok(net::socket_with(
        AddressFamily::UNIX,
        SocketType::SEQPACKET,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )?)
}

#[cfg(any(feature = "send", test))]
#[derive(Debug)]
pub struct Listener {
    fd: OwnedFd,
    path: PathBuf,
    /// The socket file's device and inode, so dropping removes only the
    /// file this listener made.
    file: (u64, u64),
}

#[cfg(any(feature = "send", test))]
impl Listener {
    /// Listens at `path`, replacing a socket file a crashed sender left
    /// behind, but never one another sender is still listening on.
    pub fn bind(path: &Path) -> Result<Self, Unavailable> {
        let fd = socket()
            .map_err(|error| Unavailable::new(format!("could not make a socket: {error}")))?;
        let address = SocketAddrUnix::new(path).map_err(|error| {
            Unavailable::new(format!(
                "{} cannot be a socket address: {error}",
                path.display()
            ))
        })?;
        match net::bind(&fd, &address) {
            Ok(()) => {}
            Err(Errno::ADDRINUSE) => {
                Self::clear_stale(path, &address)?;
                net::bind(&fd, &address).map_err(|error| {
                    Unavailable::new(format!("could not listen at {}: {error}", path.display()))
                })?;
            }
            Err(error) => {
                return Err(Unavailable::new(format!(
                    "could not listen at {}: {error}",
                    path.display()
                )));
            }
        }
        let meta = std::fs::symlink_metadata(path).map_err(|error| {
            Unavailable::new(format!("could not check {}: {error}", path.display()))
        })?;
        let listener = Self {
            fd,
            path: path.to_owned(),
            file: (meta.dev(), meta.ino()),
        };
        net::listen(&listener.fd, 8).map_err(|error| {
            Unavailable::new(format!("could not listen at {}: {error}", path.display()))
        })?;
        Ok(listener)
    }

    fn clear_stale(path: &Path, address: &SocketAddrUnix) -> Result<(), Unavailable> {
        let is_socket =
            std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket());
        if !is_socket {
            return Err(Unavailable::new(format!(
                "{} is in the way and is not a socket",
                path.display()
            )));
        }
        let probe = socket()
            .map_err(|error| Unavailable::new(format!("could not make a socket: {error}")))?;
        match net::connect(&probe, address) {
            // A full backlog still means someone is listening.
            Ok(()) | Err(Errno::AGAIN) => Err(Unavailable::new(
                "another Catchlight Stage is already running and sending to OBS",
            )),
            Err(Errno::CONNREFUSED) => std::fs::remove_file(path).map_err(|error| {
                Unavailable::new(format!(
                    "could not remove the stale socket {}: {error}",
                    path.display()
                ))
            }),
            Err(error) => Err(Unavailable::new(format!(
                "could not check whether {} is in use: {error}",
                path.display()
            ))),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A waiting connection from a process of this user, if there is one.
    pub fn accept(&self) -> io::Result<Option<Connection>> {
        loop {
            let fd = match net::accept_with(&self.fd, SocketFlags::NONBLOCK | SocketFlags::CLOEXEC)
            {
                Ok(fd) => fd,
                Err(Errno::AGAIN) => return Ok(None),
                Err(Errno::INTR | Errno::CONNABORTED) => continue,
                Err(error) => return Err(error.into()),
            };
            let ours = net::sockopt::socket_peercred(&fd)
                .is_ok_and(|peer| peer.uid == rustix::process::getuid());
            if ours {
                return Ok(Some(Connection { fd }));
            }
        }
    }
}

#[cfg(any(feature = "send", test))]
impl Drop for Listener {
    fn drop(&mut self) {
        let same = std::fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| (meta.dev(), meta.ino()) == self.file);
        if same {
            std::fs::remove_file(&self.path).ok();
        }
    }
}

/// What one non-blocking receive found.
#[derive(Debug)]
pub enum Received {
    /// A message of this many bytes, with any descriptors it carried.
    Message(usize, Vec<OwnedFd>),
    Nothing,
    Closed,
}

#[derive(Debug)]
pub struct Connection {
    fd: OwnedFd,
}

impl Connection {
    /// Connects to a listener at `path` without waiting.
    pub fn connect(path: &Path) -> io::Result<Self> {
        let fd = socket()?;
        let address = SocketAddrUnix::new(path)?;
        net::connect(&fd, &address)?;
        Ok(Self { fd })
    }

    /// Sends one message. A peer that has stopped reading long enough to
    /// fill its queue gets `WouldBlock`.
    pub fn send(&self, bytes: &[u8], handles: &[&OwnedFd]) -> io::Result<()> {
        let handles: Vec<BorrowedFd<'_>> = handles.iter().map(|fd| fd.as_fd()).collect();
        let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_HANDLES))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !handles.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&handles)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "too many descriptors for one message",
            ));
        }
        let sent = net::sendmsg(
            &self.fd,
            &[io::IoSlice::new(bytes)],
            &mut control,
            SendFlags::DONTWAIT | SendFlags::NOSIGNAL,
        )?;
        if sent == bytes.len() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "message sent in part",
            ))
        }
    }

    /// Receives one message into `buffer` without waiting. A message too
    /// long for it, or with too many descriptors, is an error.
    pub fn receive(&self, buffer: &mut [u8; MAX_MESSAGE]) -> io::Result<Received> {
        let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_HANDLES))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let got = loop {
            match net::recvmsg(
                &self.fd,
                &mut [io::IoSliceMut::new(buffer)],
                &mut control,
                RecvFlags::DONTWAIT | RecvFlags::CMSG_CLOEXEC,
            ) {
                Ok(got) => break got,
                Err(Errno::AGAIN) => return Ok(Received::Nothing),
                Err(Errno::INTR) => {}
                Err(Errno::CONNRESET) => return Ok(Received::Closed),
                Err(error) => return Err(error.into()),
            }
        };
        // Taking the descriptors first means they are closed, not leaked,
        // whatever is wrong with the message.
        let mut handles = Vec::new();
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = message {
                handles.extend(fds);
            }
        }
        if got.flags.contains(ReturnFlags::TRUNC) || got.flags.contains(ReturnFlags::CTRUNC) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a message too long for the protocol",
            ));
        }
        if got.bytes == 0 && handles.is_empty() {
            return Ok(Received::Closed);
        }
        Ok(Received::Message(got.bytes, handles))
    }
}

impl AsFd for Connection {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_left_by_a_crashed_sender_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.sock");
        // A bound socket whose owner died without removing the file.
        let crashed = socket().unwrap();
        net::bind(&crashed, &SocketAddrUnix::new(&path).unwrap()).unwrap();
        drop(crashed);
        assert!(path.exists());

        let listener = Listener::bind(&path).unwrap();
        let client = Connection::connect(&path).unwrap();
        assert!(listener.accept().unwrap().is_some());
        drop(client);
    }

    #[test]
    fn a_live_sender_keeps_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.sock");
        let first = Listener::bind(&path).unwrap();
        let second = Listener::bind(&path).unwrap_err();
        assert!(second.to_string().contains("already running"), "{second}");
        // The first still answers.
        let _client = Connection::connect(&path).unwrap();
        assert!(first.accept().unwrap().is_some());
    }

    #[test]
    fn a_file_that_is_not_a_socket_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.sock");
        std::fs::write(&path, b"keep me").unwrap();
        let error = Listener::bind(&path).unwrap_err();
        assert!(error.to_string().contains("not a socket"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
    }

    #[test]
    fn a_listener_removes_only_its_own_socket_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.sock");
        drop(Listener::bind(&path).unwrap());
        assert!(!path.exists());

        let listener = Listener::bind(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let replacement = Listener::bind(&path).unwrap();
        drop(listener);
        assert!(
            path.exists(),
            "dropping the old listener removed the new one's file"
        );
        drop(replacement);
    }

    #[test]
    fn descriptors_travel_with_their_message_and_nothing_waits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stage.sock");
        let listener = Listener::bind(&path).unwrap();
        assert!(listener.accept().unwrap().is_none());
        let client = Connection::connect(&path).unwrap();
        let server = listener.accept().unwrap().unwrap();
        let mut buffer = [0; MAX_MESSAGE];
        assert!(matches!(
            server.receive(&mut buffer).unwrap(),
            Received::Nothing
        ));

        let file: OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
        server.send(b"pool", &[&file, &file]).unwrap();
        let Received::Message(length, handles) = client.receive(&mut buffer).unwrap() else {
            panic!("nothing arrived");
        };
        assert_eq!(&buffer[..length], b"pool");
        assert_eq!(handles.len(), 2);

        drop(server);
        assert!(matches!(
            client.receive(&mut buffer).unwrap(),
            Received::Closed
        ));
    }
}
