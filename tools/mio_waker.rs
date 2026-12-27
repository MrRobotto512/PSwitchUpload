//! ps5upload-nx: a waker for Horizon OS on the Switch, which has no pipe or eventfd: a UDP
//! socket on loopback, connected to itself. Any thread's `wake` makes the poll return.
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};

#[derive(Debug)]
pub(crate) struct Waker {
    sock: UdpSocket,
}

impl Waker {
    pub(crate) fn new_unregistered() -> io::Result<Waker> {
        let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        sock.connect(sock.local_addr()?)?;
        sock.set_nonblocking(true)?;
        Ok(Waker { sock })
    }

    pub(crate) fn wake(&self) -> io::Result<()> {
        match self.sock.send(&[1]) {
            Ok(_) => Ok(()),
            // A full buffer already holds a wake-up.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) if e.raw_os_error() == Some(libc::ENOBUFS) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn fd(&self) -> Option<RawFd> {
        Some(self.sock.as_raw_fd())
    }

    pub(crate) fn woken(&self) -> bool {
        false
    }

    pub(crate) fn ack_and_reset(&self) {
        let mut b = [0u8; 8];
        while self.sock.recv(&mut b).is_ok() {}
    }
}
