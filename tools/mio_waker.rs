//! ps5upload-nx: a waker for Horizon OS on the Switch, which has no pipe or eventfd: a UDP
//! socket on loopback, connected to itself. Any thread's `wake` makes the poll return.
//!
//! The Switch's sleep ends every socket, this one too: a send then fails ("Broken pipe"), which
//! the callers of `wake` take for the end of the world. So a wake never fails here: a socket
//! that broke is noted, and the poll loop (selector/poll.rs, which never waits longer than
//! 100 ms on this system) puts a new one in its place with `mend`.
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

/// How many sockets were replaced, for whoever writes the log.
pub static MENDED: AtomicU64 = AtomicU64::new(0);
/// A test's stand-in for the sleep (Linux, `--cfg ps5nx_loop`): every waker's socket is shut the
/// next time it is used.
#[cfg(ps5nx_loop)]
static SLEPT: AtomicU64 = AtomicU64::new(0);

/// ... and the next polls are refused, as the network service might just after one.
#[cfg(ps5nx_loop)]
static REFUSE: AtomicU64 = AtomicU64::new(0);
/// Polls the system refused: all of them, and those in a row (selector/poll.rs).
pub(crate) static REFUSED: AtomicU64 = AtomicU64::new(0);
pub(crate) static IN_A_ROW: AtomicU64 = AtomicU64::new(0);

#[cfg(ps5nx_loop)]
#[no_mangle]
pub extern "C" fn ps5nx_test_sleep() {
    SLEPT.fetch_add(1, Relaxed);
    REFUSE.store(15, Relaxed);
}

#[no_mangle]
pub extern "C" fn ps5nx_polls_refused() -> u64 {
    REFUSED.load(Relaxed)
}

/// Whether this poll is to fail (only ever in that test).
pub(crate) fn refuse_now() -> bool {
    #[cfg(ps5nx_loop)]
    return REFUSE.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok();
    #[cfg(not(ps5nx_loop))]
    false
}

#[no_mangle]
pub extern "C" fn ps5nx_wakers_mended() -> u64 {
    MENDED.load(Relaxed)
}

#[derive(Debug)]
pub(crate) struct Waker {
    sock: Mutex<UdpSocket>,
    fd: AtomicI32,
    broken: AtomicBool,
    #[cfg(ps5nx_loop)]
    slept: AtomicU64,
}

fn pair() -> io::Result<UdpSocket> {
    let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    sock.connect(sock.local_addr()?)?;
    sock.set_nonblocking(true)?;
    Ok(sock)
}

impl Waker {
    pub(crate) fn new_unregistered() -> io::Result<Waker> {
        let sock = pair()?;
        Ok(Waker {
            fd: AtomicI32::new(sock.as_raw_fd()),
            sock: Mutex::new(sock),
            broken: AtomicBool::new(false),
            #[cfg(ps5nx_loop)]
            slept: AtomicU64::new(SLEPT.load(Relaxed)),
        })
    }

    #[cfg(ps5nx_loop)]
    fn test_sleep(&self, sock: &UdpSocket) {
        let n = SLEPT.load(Relaxed);
        if self.slept.swap(n, Relaxed) != n {
            unsafe { libc::shutdown(sock.as_raw_fd(), libc::SHUT_RDWR) };
        }
    }

    pub(crate) fn wake(&self) -> io::Result<()> {
        let sock = self.sock.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(ps5nx_loop)]
        self.test_sleep(&sock);
        match sock.send(&[1]) {
            Ok(_) => {}
            // A full buffer already holds a wake-up.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) if e.raw_os_error() == Some(libc::ENOBUFS) => {}
            // The socket is gone. The poll comes round by itself and mends it.
            Err(_) => self.broken.store(true, Relaxed),
        }
        Ok(())
    }

    pub(crate) fn fd(&self) -> Option<RawFd> {
        Some(self.fd.load(Relaxed))
    }

    pub(crate) fn woken(&self) -> bool {
        false
    }

    pub(crate) fn ack_and_reset(&self) {
        let sock = self.sock.lock().unwrap_or_else(|e| e.into_inner());
        let mut b = [0u8; 8];
        loop {
            match sock.recv(&mut b) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.broken.store(true, Relaxed);
                    break;
                }
            }
        }
    }

    /// A new socket in place of one that broke (`bad`: the poll itself said so). Gives the
    /// descriptor to poll on from now on: the new one, or -1 (which a poll passes over) until
    /// one can be made.
    pub(crate) fn mend(&self, bad: bool) -> Option<RawFd> {
        let mut sock = self.sock.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(ps5nx_loop)]
        self.test_sleep(&sock);
        if bad {
            self.broken.store(true, Relaxed);
        }
        if !self.broken.load(Relaxed) {
            return None;
        }
        let fd = match pair() {
            Ok(new) => {
                let fd = new.as_raw_fd();
                *sock = new;
                self.broken.store(false, Relaxed);
                MENDED.fetch_add(1, Relaxed);
                fd
            }
            Err(_) => -1,
        };
        self.fd.store(fd, Relaxed);
        Some(fd)
    }
}
