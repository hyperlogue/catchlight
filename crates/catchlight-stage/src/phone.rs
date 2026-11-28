//! A phone tracking the performer's face: an app on it streams over UDP to
//! the socket here, which keeps asking it to.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use catchlight_tracking::phone::{
    IFACIALMOCAP_PORT, IFACIALMOCAP_REQUEST, VTUBE_STUDIO_PORT, read_ifacialmocap,
    read_vtube_studio, vtube_studio_request,
};

use crate::tracking::{Sight, Source};

/// How long `look` waits for a datagram before it lets tracking check
/// whether to stop.
const WAIT: Duration = Duration::from_millis(50);
/// Silence for this long means the face is lost: the app streams at 60 Hz.
const SILENCE: Duration = Duration::from_millis(300);
/// How often to ask again. `VTube Studio` streams for as long as it was
/// asked to; iFacialMocap is asked once, and again only while silent.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// How long each `VTube Studio` request asks it to stream for.
const ASK_FOR: Duration = Duration::from_secs(3);

/// The app on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneApp {
    IFacialMocap,
    VtubeStudio,
}

impl PhoneApp {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::IFacialMocap => "iFacialMocap",
            Self::VtubeStudio => "VTube Studio",
        }
    }

    /// Where the app takes requests on a phone at `ip`.
    #[must_use]
    pub const fn address(self, ip: IpAddr) -> SocketAddr {
        match self {
            Self::IFacialMocap => SocketAddr::new(ip, IFACIALMOCAP_PORT),
            Self::VtubeStudio => SocketAddr::new(ip, VTUBE_STUDIO_PORT),
        }
    }

    /// Where the app on a phone at `ip` streams to here: iFacialMocap
    /// always sends to its own port, `VTube Studio` to whichever port it is
    /// asked to.
    #[must_use]
    pub const fn local(self, ip: IpAddr) -> SocketAddr {
        let port = match self {
            Self::IFacialMocap => IFACIALMOCAP_PORT,
            Self::VtubeStudio => 0,
        };
        let any = match ip {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        SocketAddr::new(any, port)
    }
}

#[derive(Debug)]
pub struct Phone {
    app: PhoneApp,
    socket: UdpSocket,
    phone: SocketAddr,
    request: Vec<u8>,
    asked: Option<Instant>,
    heard: Option<Instant>,
    datagram: Vec<u8>,
}

impl Phone {
    /// Opens the socket for `app` on the phone at `ip`.
    pub fn open(app: PhoneApp, ip: IpAddr) -> Result<Self, String> {
        Self::between(app, app.address(ip), app.local(ip))
    }

    /// Opens a socket at `local` for `app` listening at `phone`.
    pub fn between(app: PhoneApp, phone: SocketAddr, local: SocketAddr) -> Result<Self, String> {
        let socket = UdpSocket::bind(local)
            .map_err(|e| format!("could not listen on UDP port {}: {e}", local.port()))?;
        socket
            .set_read_timeout(Some(WAIT))
            .map_err(|e| e.to_string())?;
        let request = match app {
            PhoneApp::IFacialMocap => IFACIALMOCAP_REQUEST.to_vec(),
            PhoneApp::VtubeStudio => {
                let port = socket.local_addr().map_err(|e| e.to_string())?.port();
                vtube_studio_request(port, ASK_FOR.as_secs_f32())
            }
        };
        Ok(Self {
            app,
            socket,
            phone,
            request,
            asked: None,
            heard: None,
            datagram: vec![0; 65536],
        })
    }

    fn ask(&mut self, now: Instant) -> Result<(), String> {
        let due = self.asked.is_none_or(|asked| now - asked >= ASK_EVERY);
        let wanted = match self.app {
            PhoneApp::IFacialMocap => self.heard.is_none_or(|heard| now - heard >= SILENCE),
            PhoneApp::VtubeStudio => true,
        };
        if due && wanted {
            self.asked = Some(now);
            if let Err(error) = self.socket.send_to(&self.request, self.phone) {
                // A phone not yet on the network is waited for.
                if !matches!(
                    error.kind(),
                    ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable
                ) {
                    return Err(format!("could not reach {}: {error}", self.phone));
                }
            }
        }
        Ok(())
    }
}

impl Source for Phone {
    fn look(&mut self, mirrored: bool) -> Result<Sight, String> {
        self.ask(Instant::now())?;
        let (size, from) = match self.socket.recv_from(&mut self.datagram) {
            Ok(received) => received,
            // Windows reports an earlier request that found no listener on
            // the next receive.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset
                ) =>
            {
                let lost = self.heard.is_some_and(|heard| heard.elapsed() >= SILENCE);
                return Ok(if lost { Sight::NoFace } else { Sight::Nothing });
            }
            Err(error) => return Err(error.to_string()),
        };
        if from.ip() != self.phone.ip() {
            return Ok(Sight::Nothing);
        }
        let datagram = &self.datagram[..size];
        let face = match self.app {
            PhoneApp::IFacialMocap => read_ifacialmocap(datagram).map(Some),
            PhoneApp::VtubeStudio => read_vtube_studio(datagram),
        };
        Ok(match face {
            Ok(Some(face)) => {
                self.heard = Some(Instant::now());
                Sight::Face(face.controls(mirrored))
            }
            Ok(None) => {
                self.heard = Some(Instant::now());
                Sight::NoFace
            }
            // One bad datagram is dropped, as UDP may drop any.
            Err(_) => Sight::Nothing,
        })
    }
}
