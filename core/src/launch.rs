//! Sending the helper to the PS5's program loader, in the order the desktop app does it
//! (ps5upload-core/src/payload_lifecycle.rs): the loader's connection first, then the old helper
//! is asked to stop and waited for, then the image goes over whole.
use std::io::Write;
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::client::{Console, Event, Inner};
use crate::gen;

fn at(host: &str, port: u16) -> Result<SocketAddr, String> {
    format!("{host}:{port}").parse().map_err(|_| format!("{host} is not an address like 192.168.1.20"))
}

fn reset(s: &TcpStream) {
    let _ = socket2::SockRef::from(s).set_linger(Some(Duration::ZERO));
}

/// Not for the loader's port: it serves one connection at a time.
async fn is_open(to: SocketAddr) -> bool {
    tokio::task::spawn_blocking(move || TcpStream::connect_timeout(&to, Duration::from_millis(800)).map(|s| reset(&s)).is_ok()).await.unwrap_or(false)
}

async fn closes(to: SocketAddr, limit: Duration) -> bool {
    let t = Instant::now();
    while is_open(to).await {
        if t.elapsed() > limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    true
}

/// A loader that refuses is often only between two programs: tried again for a while.
async fn loader(to: SocketAddr) -> Result<TcpStream, String> {
    tokio::task::spawn_blocking(move || {
        let t = Instant::now();
        loop {
            match TcpStream::connect_timeout(&to, Duration::from_secs(5)) {
                Ok(s) => return Ok(s),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused && t.elapsed() < Duration::from_secs(8) => {
                    std::thread::sleep(Duration::from_millis(500))
                }
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    return Err("The PS5 is on, but its program loader is not running. Run your jailbreak on the PS5 (with an ELF loader on port 9021), then try again.".into())
                }
                Err(_) => return Err(format!("No answer from {}. Check that the PS5 is on, on the same network, and that the address is right.", to.ip())),
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn write_image(s: &mut TcpStream, elf: &[u8], mut told: impl FnMut(usize)) -> std::io::Result<()> {
    let run = |s: &mut TcpStream, told: &mut dyn FnMut(usize)| {
        s.set_write_timeout(Some(Duration::from_secs(20)))?;
        for (n, c) in elf.chunks(64 * 1024).enumerate() {
            s.write_all(c)?;
            told(n * 64 * 1024 + c.len());
        }
        // The end of the image: the loader starts it now.
        s.shutdown(Shutdown::Write)
    };
    let r = run(s, &mut told);
    if r.is_err() {
        reset(s); // so the loader drops the part it has instead of running it
    }
    r
}

/// Stops the helper that is running, when it is one that knows this device. Another one ends by
/// itself when the new helper starts.
async fn stop_old(i: &Arc<Inner>, c: &Console) -> Result<(), String> {
    let port = at(&c.host, i.cfg.helper_port)?;
    if !is_open(port).await {
        return Ok(());
    }
    i.send(Event::Launch("Stopping the old helper".into()));
    let key = ava1::hex::decode(&c.key).and_then(|k| k.try_into().ok());
    let t = ava1::session::Timing { handshake: Duration::from_secs(4), ..Default::default() };
    let Ok(s) = ava1::session::connect_expecting(&i.addr(&c.host), key, i.me.clone(), i.peers.clone(), &i.cfg.name, t).await else {
        return Ok(());
    };
    if s.pairing_pending() {
        return Ok(());
    }
    use ava1::wire::Message;
    let ask = gen::MgmtText { body: br#"{"if_idle":true}"#.to_vec(), more: None }.to_bytes().map_err(|e| e.to_string())?;
    match s.rpc_within(gen::METHOD_NODE_SHUTDOWN, &ask, Duration::from_secs(5)).await {
        Ok(r) if r.status != gen::STATUS_OK && String::from_utf8_lossy(&r.body).contains("helper_working") => {
            return Err("The helper on the PS5 is in the middle of something. Try again when it is done.".into());
        }
        _ => {}
    }
    drop(s);
    // The next port up stays open until the old process is really gone.
    let life = at(&c.host, i.cfg.helper_port + 1)?;
    closes(port, Duration::from_secs(20)).await;
    closes(life, Duration::from_secs(75)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(())
}

/// `Some` is what to ask the person next (a code, most often); `None` when it is connected.
pub async fn launch(i: &Arc<Inner>, c: &Console) -> Result<Option<Event>, String> {
    let to = at(&c.host, i.cfg.loader_port)?;
    i.send(Event::Launch("Looking for the PS5's program loader".into()));
    let path = i.cfg.elf.clone();
    let mut elf = tokio::task::spawn_blocking(move || std::fs::read(path)).await.map_err(|e| e.to_string())?.map_err(|e| format!("The helper file is missing from this app: {e}"))?;
    let mut s = loader(to).await?;
    let t = Instant::now();
    if let Err(e) = stop_old(i, c).await {
        reset(&s);
        return Err(e);
    }
    if t.elapsed() > Duration::from_secs(10) {
        reset(&s);
        drop(s);
        s = loader(to).await?;
    }
    // The new helper trusts this device, and proves it is the one this device sent.
    let tokens = ava1::launch::LaunchTokens::at(&i.cfg.dir.join("launch_tokens"));
    if let Err(e) = ava1::trust::stamp_program(&mut elf, Some(&i.me.public()), || tokens.issue().ok()) {
        crate::sys::log(&e);
    }
    let i2 = i.clone();
    tokio::task::spawn_blocking(move || {
        let (all, mut last) = (elf.len(), 101);
        write_image(&mut s, &elf, |n| {
            let pct = n * 100 / all;
            if pct != last {
                last = pct;
                i2.send(Event::Launch(format!("Sending the helper, {pct}%")));
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Sending the helper stopped: {e}"))?;
    i.send(Event::Launch("Waiting for the helper to start".into()));
    // A new helper has a new key when it lost its data: the token vouches for it.
    let fresh = Console { key: String::new(), ..c.clone() };
    let t = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        match i.try_open(&fresh).await {
            Some(Event::NoHelper { .. }) if t.elapsed() < Duration::from_secs(60) => {}
            Some(Event::NoHelper { .. }) => {
                return Err("The PS5 took the helper, but it did not start within a minute. Restart the PS5's jailbreak and try again.".into())
            }
            other => return Ok(other),
        }
    }
}
