//! Finding consoles on the home network: the question PS5s answer themselves (awake or resting,
//! when Remote Play is on), and every address's helper port for the ones already running it.
//! The loader's port is never tried: a stray connection there can disturb a console that is
//! still loading its programs.
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub host: String,
    pub name: String,
    pub helper: bool,
    /// Its network id, when it answered itself: the same after its address changes.
    pub mac: String,
}

const ASK: &[u8] = b"SRCH * HTTP/1.1\ndevice-discovery-protocol-version:00030010\n\0";

/// A PS5's name and network id.
fn answer(text: &str) -> Option<(String, String)> {
    let field = |k: &str| text.lines().filter_map(|l| l.split_once(':')).find(|(a, _)| a.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string());
    field("host-type").filter(|t| t.eq_ignore_ascii_case("PS5"))?;
    Some((field("host-name").unwrap_or_default(), field("host-id").unwrap_or_default()))
}

async fn ask(bcast: Ipv4Addr) -> std::io::Result<Vec<Found>> {
    let s = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
    s.set_broadcast(true)?;
    let mut found: Vec<Found> = Vec::new();
    let mut buf = [0u8; 2048];
    for _ in 0..3 {
        let _ = s.send_to(ASK, SocketAddr::from((bcast, 9302))).await;
        let until = tokio::time::Instant::now() + Duration::from_millis(700);
        while let Ok(Ok((n, from))) = tokio::time::timeout_at(until, s.recv_from(&mut buf)).await {
            let host = from.ip().to_string();
            if let Some((name, mac)) = answer(&String::from_utf8_lossy(&buf[..n])) {
                if !found.iter().any(|f| f.host == host) {
                    found.push(Found { host, name, helper: false, mac });
                }
            }
        }
    }
    Ok(found)
}

async fn helpers(ip: Ipv4Addr, port: u16) -> Vec<String> {
    let [a, b, c, me] = ip.octets();
    // The Switch has few sockets to give: a handful at a time.
    let room = Arc::new(tokio::sync::Semaphore::new(24));
    let mut all = tokio::task::JoinSet::new();
    for d in (1..255).filter(|d| *d != me) {
        let room = room.clone();
        all.spawn(async move {
            let _turn = room.acquire_owned().await.ok()?;
            let to = SocketAddr::from((Ipv4Addr::new(a, b, c, d), port));
            let s = tokio::time::timeout(Duration::from_millis(450), tokio::net::TcpStream::connect(to)).await.ok()?.ok()?;
            drop(s);
            Some(to.ip().to_string())
        });
    }
    let mut v = Vec::new();
    while let Some(r) = all.join_next().await {
        v.extend(r.ok().flatten());
    }
    v
}

pub async fn find(port: u16) -> Vec<Found> {
    let Some(ip) = crate::sys::ip() else { return Vec::new() };
    let [a, b, c, _] = ip.octets();
    let (asked, up) = tokio::join!(ask(Ipv4Addr::new(a, b, c, 255)), helpers(ip, port));
    let mut found = asked.unwrap_or_default();
    for host in up {
        match found.iter_mut().find(|f| f.host == host) {
            Some(f) => f.helper = true,
            None => found.push(Found { host, name: String::new(), helper: true, mac: String::new() }),
        }
    }
    found.sort_by_key(|f| (!f.helper, f.host.parse::<Ipv4Addr>().map_or(0, u32::from)));
    found
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_ps5_counts() {
        let ok = "HTTP/1.1 200 Ok\nhost-id:AA\nhost-type:PS5\nhost-name:Living Room\n";
        assert_eq!(super::answer(ok), Some(("Living Room".into(), "AA".into())));
        assert_eq!(super::answer(&ok.replace("PS5", "PS4")), None);
        assert_eq!(super::answer("junk"), None);
    }
}
