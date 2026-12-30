//! A PS5's Remote Play service for the tests (not in the Switch build): it answers discovery, wakes,
//! registers with a PIN, opens a session, asks for a passcode, and streams numbered pictures and
//! sound with the real encryption and error correction, losing packets when told to.
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aes::cipher::KeyIvInit;
use base64::Engine as _;

use crate::play::{Machine, Pad};
use crate::rp_regist::{generate_iv, generate_seed};
use crate::rp_regist_keys::PS5_AERO_KEY;
use crate::rp_session::{ambassador, auth_decrypt, auth_encrypt, b64, bright};
use crate::rp_stream::crypto::{Ecdh, GkCrypt};
use crate::rp_stream::proto::{self, get_bytes, get_u, kind};

pub const PIN: u32 = 12345678;
pub const ACCOUNT: &str = "iHdmVUQzIhE=";
pub const REGIST_HEX: &str = "3161326233633464"; // "1a2b3c4d"
pub const RP_KEY_HEX: &str = "00112233445566778899aabbccddeeff";
/// Parameters as `refs::write::header_h264(0)` writes them, then a picture's.
pub const HEADER: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0, 0x1e, 0xff, 0, 0, 0, 1, 0x68, 0xee];

#[derive(Default)]
pub struct Seen {
    pub feedback: Mutex<Vec<(u8, Vec<u8>)>>,
    pub messages: Mutex<Vec<u64>>,
    pub launch: Mutex<String>,
    pub streaming_type: AtomicU32,
    pub sessions: AtomicU32,
    pub wrong_passcodes: AtomicU32,
    pub frames: AtomicU64,
    pub errors: Mutex<Vec<String>>,
    /// The frames it was told were lost: the first and the last of each telling.
    pub lost: Mutex<Vec<(u16, u16)>>,
}

#[derive(Clone, Default)]
pub struct Options {
    pub asleep: bool,
    pub passcode: Option<String>,
    /// Of a hundred video packets, how many are lost.
    pub loss: u32,
    /// The console refuses this many session starts first.
    pub in_use: u32,
    /// Ends the stream itself after this many pictures.
    pub quit_after: Option<u64>,
    /// Told of lost frames, it does not repair with a small picture built on an older one,
    /// as a PS5 does: only a whole picture that is asked for helps.
    pub no_repairs: bool,
}

pub struct Console {
    pub seen: Arc<Seen>,
    stop: Arc<AtomicBool>,
    pub threads: Vec<std::thread::JoinHandle<()>>,
}

struct Shared {
    o: Options,
    seen: Arc<Seen>,
    stop: Arc<AtomicBool>,
    awake: AtomicBool,
    in_use: AtomicU32,
    nonce: [u8; 16],
}

impl Drop for Console {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// Picture `n`: its number, then bytes that follow from it.
pub fn picture(n: u32, key: bool, size: usize) -> Vec<u8> {
    let mut v = vec![0, 0, 0, 1, if key { 0x65 } else { 0x41 }];
    // In base 128, so that no start code comes about.
    v.extend([21, 14, 7, 0].map(|k| (n >> k) as u8 | 0x80));
    let mut x = n.wrapping_mul(2_654_435_761) | 1;
    while v.len() < size {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        // No start codes inside.
        v.push(x as u8 | 1);
    }
    v
}

/// Picture `n` as a repair after a loss: built on the picture `back` before the one before it,
/// which its first bytes say as a PS5's H.264 does.
pub fn repair(n: u32, back: u32, size: usize) -> Vec<u8> {
    let mut v = crate::rp_stream::refs::write::built_h264(0, n & 15, back);
    v.extend([21, 14, 7, 0].map(|k| (n >> k) as u8 | 0x80));
    let mut x = n.wrapping_mul(2_654_435_761) | 1;
    while v.len() < size {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        v.push(x as u8 | 1);
    }
    v
}

fn picture_size(n: u32, key: bool, kbps: u32, fps: u32) -> usize {
    let mean = kbps as usize * 125 / fps as usize;
    if key { mean * 4 } else { mean / 2 + (n as usize * 7919) % mean }
}

/// Checks a unit that came out at the other end.
/// The picture's number, whether it is a whole one, and for a repair the number of the picture
/// it is built on.
pub fn check_picture(au: &[u8], kbps: u32, fps: u32) -> Result<(u32, bool, Option<u32>), String> {
    use crate::rp_stream::refs::{slice, Slice};
    let au = au.strip_prefix(HEADER).unwrap_or(au);
    if au.len() < 12 {
        return Err(format!("{} bytes", au.len()));
    }
    let number = |b: &[u8]| b.iter().fold(0u32, |n, b| n << 7 | u32::from(b & 0x7f));
    // A repair says in its first bytes what it is built on, where the others have their number.
    if au[4] == 0x41 && au[5] & 0x60 == 0x60 {
        let n = number(&au[9..12]);
        let Some(Slice::Built(Some(back))) = slice(false, 0, au) else { return Err(format!("repair {n}: its first bytes are not read")) };
        if au != repair(n, back, picture_size(n, false, kbps, fps)) || back == 0 || back >= n {
            return Err(format!("repair {n} ({back} back, {} bytes) is damaged", au.len()));
        }
        return Ok((n, false, Some(n - back - 1)));
    }
    let n = number(&au[6..9]);
    let key = au[4] == 0x65;
    if au != picture(n, key, picture_size(n, key, kbps, fps)) {
        return Err(format!("picture {n} (key {key}, {} bytes) is damaged", au.len()));
    }
    Ok((n, key, None))
}
impl Console {
    /// Answers on `ip` (each test takes its own 127.x address).
    pub fn start(ip: &str, o: Options) -> Console {
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Seen::default());
        let s = Arc::new(Shared {
            awake: AtomicBool::new(!o.asleep),
            in_use: AtomicU32::new(o.in_use),
            o,
            seen: seen.clone(),
            stop: stop.clone(),
            nonce: std::array::from_fn(|i| (i * 37 + 11) as u8),
        });
        let udp = |port: u16| {
            let u = UdpSocket::bind((ip, port)).unwrap_or_else(|e| panic!("{ip}:{port}: {e}"));
            u.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            u
        };
        let (ddp, search, stream) = (udp(9302), udp(9295), udp(9296));
        let tcp = TcpListener::bind((ip, 9295)).unwrap();
        tcp.set_nonblocking(true).unwrap();
        // One session's keys pass from the control connection to the stream.
        let keys: Arc<Mutex<Option<([u8; 16], [u8; 16])>>> = Arc::default();
        let mut threads = Vec::new();
        let t = s.clone();
        threads.push(std::thread::spawn(move || discovery(&t, &ddp)));
        let t = s.clone();
        threads.push(std::thread::spawn(move || {
            let mut b = [0u8; 64];
            while !t.stop.load(SeqCst) {
                if let Ok((n, from)) = search.recv_from(&mut b) {
                    if &b[..n] == b"SRC3" {
                        let _ = search.send_to(b"RES3", from);
                    }
                }
            }
        }));
        let (t, k) = (s.clone(), keys.clone());
        threads.push(std::thread::spawn(move || {
            let mut open = Vec::new();
            while !t.stop.load(SeqCst) {
                match tcp.accept() {
                    Ok((c, _)) => {
                        let (t, k) = (t.clone(), k.clone());
                        c.set_nonblocking(false).unwrap();
                        open.push(std::thread::spawn(move || {
                            if let Err(e) = answer(&t, c, &k) {
                                t.seen.errors.lock().unwrap().push(format!("tcp: {e}"));
                            }
                        }));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            for o in open {
                let _ = o.join();
            }
        }));
        threads.push(std::thread::spawn(move || {
            while !s.stop.load(SeqCst) {
                if let Err(e) = (Stream { u: &stream, s: &s, keys: &keys, to: None, tag: 0, mine: 0x1234_5678, seq: 0x1234_5678, local: None, remote: None, pos: 0, signed: false }).run() {
                    if e != "stopped" {
                        s.seen.errors.lock().unwrap().push(format!("stream: {e}"));
                    }
                }
            }
        }));
        Console { seen, stop, threads }
    }
}

fn discovery(s: &Shared, u: &UdpSocket) {
    let mut b = [0u8; 1024];
    let mut wake: Option<Instant> = None;
    while !s.stop.load(SeqCst) {
        if wake.is_some_and(|t| t.elapsed() > Duration::from_millis(700)) {
            s.awake.store(true, SeqCst);
        }
        let Ok((n, from)) = u.recv_from(&mut b) else { continue };
        let q = String::from_utf8_lossy(&b[..n]).into_owned();
        if q.starts_with("SRCH") {
            let head = if s.awake.load(SeqCst) { "200 Ok" } else { "620 Server Standby" };
            let a = format!("HTTP/1.1 {head}\nhost-id:F5E4D3C2B1A0\nhost-type:PS5\nhost-name:Living Room\nhost-request-port:997\ndevice-discovery-protocol-version:00030010\nsystem-version:09600004\n");
            let _ = u.send_to(a.as_bytes(), from);
        } else if q.starts_with("WAKEUP") {
            // The registration key read as a number.
            if q.contains(&format!("user-credential:{}\n", 0x1a2b_3c4d)) && q.ends_with('\0') {
                wake.get_or_insert_with(Instant::now);
            } else {
                s.seen.errors.lock().unwrap().push(format!("wake-up refused: {q:?}"));
            }
        }
    }
}

fn answer(s: &Shared, mut c: TcpStream, keys: &Mutex<Option<([u8; 16], [u8; 16])>>) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    c.set_read_timeout(Some(Duration::from_secs(5))).map_err(e)?;
    let mut raw = Vec::new();
    let mut b = [0u8; 4096];
    let head = loop {
        let n = c.read(&mut b).map_err(e)?;
        if n == 0 {
            return Err("closed before asking".into());
        }
        raw.extend_from_slice(&b[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let text = String::from_utf8_lossy(&raw[..head]).into_owned();
    let get = |k: &str| text.lines().filter_map(|l| l.split_once(": ")).find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    if text.starts_with("POST /sie/ps5/rp/sess/rgst") {
        let len: usize = get("Content-Length").parse().unwrap_or(0);
        while raw.len() < head + len {
            let n = c.read(&mut b).map_err(e)?;
            if n == 0 {
                return Err("closed in the body".into());
            }
            raw.extend_from_slice(&b[..n]);
        }
        let body = &raw[head..];
        // The nonce, from the two halves woven into the padding.
        let mut aero = [0u8; 16];
        aero[8..].copy_from_slice(&body[0xc7..0xc7 + 8]);
        aero[..8].copy_from_slice(&body[0x191..0x191 + 8]);
        let nonce: [u8; 16] = std::array::from_fn(|i| aero[i].wrapping_sub(0xd3).wrapping_sub(i as u8) ^ PS5_AERO_KEY[i * 0x20 + (body[0] >> 3) as usize]);
        let (seed, iv) = (generate_seed(PIN, (body[0x18d] & 0x1f) as usize), generate_iv(&nonce, 0));
        let mut plain = body[480..].to_vec();
        cfb_mode::Decryptor::<aes::Aes128>::new(&seed.into(), &iv.into()).decrypt(&mut plain);
        if !String::from_utf8_lossy(&plain).contains(&format!("Np-AccountId: {ACCOUNT}")) {
            return c.write_all(b"HTTP/1.1 403 Forbidden\r\nRP-Application-Reason: 80108b09\r\nContent-Length: 0\r\n\r\n").map_err(e);
        }
        let mut a = format!("PS5-RegistKey: {REGIST_HEX}\r\nRP-Key: {RP_KEY_HEX}\r\nPS5-Mac: f5e4d3c2b1a0\r\nPS5-Nickname: Living Room\r\n").into_bytes();
        cfb_mode::Encryptor::<aes::Aes128>::new(&seed.into(), &iv.into()).encrypt(&mut a);
        let mut r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", a.len()).into_bytes();
        r.extend(a);
        return c.write_all(&r).map_err(e);
    }
    if text.starts_with("GET /sie/ps5/rp/sess/init") {
        if get("RP-Registkey") != REGIST_HEX {
            return c.write_all(b"HTTP/1.1 403 Forbidden\r\nRP-Application-Reason: 80108b09\r\nContent-Length: 0\r\n\r\n").map_err(e);
        }
        if s.in_use.load(SeqCst) > 0 {
            s.in_use.fetch_sub(1, SeqCst);
            return Ok(()); // closed without a word, as a PS5 does that is still busy
        }
        return c.write_all(format!("HTTP/1.1 200 OK\r\nRP-Nonce: {}\r\nContent-Length: 0\r\n\r\n", b64(&s.nonce)).as_bytes()).map_err(e);
    }
    if !text.starts_with("GET /sie/ps5/rp/sess/ctrl") {
        return Err(format!("asked for {:?}", text.lines().next()));
    }
    let morning: [u8; 16] = unhex(RP_KEY_HEX).try_into().unwrap();
    let (brt, amb) = (bright(&s.nonce, &morning), ambassador(&s.nonce));
    let field = |k: &str, n: u64| auth_decrypt(&brt, &amb, n, &base64::engine::general_purpose::STANDARD.decode(get(k)).unwrap_or_default());
    if field("RP-Auth", 0)[..8] != unhex(REGIST_HEX) {
        return Err("RP-Auth does not decrypt to the registration key".into());
    }
    let st = field("RP-StreamingType", 4);
    s.seen.streaming_type.store(u32::from_le_bytes(st[..4].try_into().unwrap()), SeqCst);
    s.seen.sessions.fetch_add(1, SeqCst);
    c.write_all(b"HTTP/1.1 200 OK\r\nRP-Version: 1.0\r\nContent-Length: 0\r\n\r\n").map_err(e)?;
    // Our counter starts at 1, theirs went to 5 with the request.
    let (mut out, mut theirs) = (1u64, 5u64);
    let mut say = |c: &mut TcpStream, kind: u16, p: &[u8]| {
        let mut m = (p.len() as u32).to_be_bytes().to_vec();
        m.extend(kind.to_be_bytes());
        m.extend([0, 0]);
        if !p.is_empty() {
            m.extend(auth_encrypt(&brt, &amb, out, p));
            out += 1;
        }
        c.write_all(&m)
    };
    let mut hear = |c: &mut TcpStream| -> std::io::Result<Option<(u16, Vec<u8>)>> {
        let mut h = [0u8; 8];
        match c.read_exact(&mut h) {
            Err(e) if crate::net::is_read_timeout(&e) => return Ok(None),
            r => r?,
        }
        let mut p = vec![0u8; u32::from_be_bytes(h[..4].try_into().unwrap()) as usize];
        c.read_exact(&mut p)?;
        if !p.is_empty() {
            p = auth_decrypt(&brt, &amb, theirs, &p);
            theirs += 1;
        }
        Ok(Some((u16::from_be_bytes([h[4], h[5]]), p)))
    };
    if let Some(want) = &s.o.passcode {
        c.set_read_timeout(Some(Duration::from_secs(20))).map_err(e)?;
        loop {
            say(&mut c, crate::rp_login_pin::CTRL_LOGIN_PIN_REQ, &[]).map_err(e)?;
            let Some((_, p)) = hear(&mut c).map_err(e)? else { return Err("no passcode came".into()) };
            if p == want.as_bytes() {
                say(&mut c, crate::rp_login_pin::CTRL_LOGIN, &[0]).map_err(e)?;
                break;
            }
            s.seen.wrong_passcodes.fetch_add(1, SeqCst);
        }
    }
    *keys.lock().unwrap() = Some((brt, amb));
    let mut id = vec![24];
    id.extend(b"ABCDEFGHijklmnop01234567");
    say(&mut c, 0x33, &id).map_err(e)?;
    c.set_read_timeout(Some(Duration::from_millis(200))).map_err(e)?;
    let (mut beat, mut heard) = (Instant::now(), Instant::now());
    while !s.stop.load(SeqCst) {
        if beat.elapsed() > Duration::from_millis(500) {
            beat = Instant::now();
            if say(&mut c, 0xfe, &[]).is_err() {
                return Ok(());
            }
        }
        match hear(&mut c) {
            Ok(Some((0x1fe, _))) => heard = Instant::now(),
            Ok(_) => {}
            Err(_) => return Ok(()), // they left
        }
        if heard.elapsed() > Duration::from_secs(4) {
            return Err("the heartbeats went unanswered".into());
        }
    }
    Ok(())
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    r
}
fn gf_inv(a: u8) -> u8 {
    (1..=255).find(|b| gf_mul(a, *b) == 1).unwrap()
}

struct Stream<'a> {
    u: &'a UdpSocket,
    s: &'a Shared,
    keys: &'a Mutex<Option<([u8; 16], [u8; 16])>>,
    to: Option<SocketAddr>,
    tag: u32,
    mine: u32,
    seq: u32,
    local: Option<GkCrypt>,
    remote: Option<GkCrypt>,
    pos: u64,
    signed: bool,
}

fn put(out: &mut Vec<u8>, field: u32, v: &[u8]) {
    varint(out, u64::from(field) << 3 | 2);
    varint(out, v.len() as u64);
    out.extend_from_slice(v);
}
fn put_u(out: &mut Vec<u8>, field: u32, v: u64) {
    varint(out, u64::from(field) << 3);
    varint(out, v);
}
fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v > 0x7f {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

impl Stream<'_> {
    fn next_pos(&mut self, len: usize) -> u64 {
        let p = self.pos;
        self.pos += (len as u64).div_ceil(16) * 16 + 16;
        p
    }

    fn control(&mut self, chunk: u8, flags: u8, body: &[u8]) {
        let pos = if self.local.is_some() { self.next_pos(body.len()) } else { 0 };
        let mut p = vec![0u8];
        p.extend(self.tag.to_be_bytes());
        p.extend([0; 8]);
        p.extend([chunk, flags]);
        p.extend((body.len() as u16 + 4).to_be_bytes());
        p.extend(body);
        if let Some(gk) = &mut self.local {
            let mac = gk.gmac(pos, &p);
            p[5..9].copy_from_slice(&mac);
            p[9..13].copy_from_slice(&(pos as u32).to_be_bytes());
        }
        let _ = self.u.send_to(&p, self.to.unwrap());
    }

    fn data(&mut self, kind: u8, msg: &[u8]) {
        let mut b = self.seq.to_be_bytes().to_vec();
        self.seq = self.seq.wrapping_add(1);
        b.extend([0, 1, 0, 0, kind]);
        b.extend(msg);
        self.control(0, 1, &b);
    }

    fn av(&mut self, video: bool, index: u16, frame: u16, dword: u32, codec: u8, tail: &[u8], data: &[u8]) -> Vec<u8> {
        let pos = self.next_pos(data.len());
        let mut p = vec![if video { 2 } else { 3 }];
        p.extend(index.to_be_bytes());
        p.extend(frame.to_be_bytes());
        p.extend(dword.to_be_bytes());
        p.push(codec);
        p.extend([0; 4]);
        p.extend((pos as u32).to_be_bytes());
        p.extend(tail);
        let mut d = data.to_vec();
        let gk = self.local.as_mut().unwrap();
        gk.apply(pos + 16, &mut d);
        p.extend(d);
        let mac = gk.gmac(pos, &p);
        p[10..14].copy_from_slice(&mac);
        p
    }

    /// Checks and opens a packet of theirs: its kind, and for control its chunk and body.
    fn open(&mut self, p: &mut [u8]) -> Result<(u8, u8, u8, Vec<u8>), String> {
        let kind = p[0] & 15;
        let (mo, ko) = match kind { 0 => (5, 9), 5 => (7, 11), 1 | 6 => (8, 4), k => return Err(format!("packet kind {k}")) };
        if let Some(gk) = &mut self.remote {
            let pos = u64::from(u32::from_be_bytes(p[ko..ko + 4].try_into().unwrap()));
            let mac: [u8; 4] = p[mo..mo + 4].try_into().unwrap();
            p[mo..mo + 4].fill(0);
            if kind == 0 || kind == 5 {
                p[ko..ko + 4].fill(0);
            }
            // Their answer to BANG leaves before they have the keys.
            let early = kind == 0 && !self.signed && mac == [0; 4];
            self.signed |= !early;
            if !early && gk.gmac(pos, p) != mac {
                return Err(format!("a packet of kind {kind} with a wrong MAC"));
            }
            if kind == 1 || kind == 6 {
                let mut b = p[12..].to_vec();
                gk.apply(pos + 16, &mut b);
                return Ok((kind, 0, 0, b));
            }
        }
        if kind == 0 {
            return Ok((0, p[13], p[14], p[17..].to_vec()));
        }
        Ok((kind, 0, 0, p[1..].to_vec()))
    }

    /// Their next whole message, acknowledged.
    fn recv(&mut self, part: &mut Vec<u8>, next: &mut Option<u32>, early: &mut BTreeMap<u32, (u8, Vec<u8>)>) -> Result<Option<(u8, Vec<u8>)>, String> {
        let mut b = [0u8; 2048];
        let Ok((n, from)) = self.u.recv_from(&mut b) else { return Ok(None) };
        if self.to.is_some_and(|t| t != from) {
            return Ok(None);
        }
        let (kind, chunk, flags, body) = self.open(&mut b[..n])?;
        if kind != 0 {
            return Ok(Some((kind, body)));
        }
        if chunk != 0 {
            return Ok(None);
        }
        let seq = u32::from_be_bytes(body[..4].try_into().unwrap());
        self.control(3, 0, &[&seq.to_be_bytes()[..], &0x19000u32.to_be_bytes(), &[0; 4]].concat());
        if next.is_none_or(|n| seq.wrapping_sub(n) < 0x8000_0000) {
            early.insert(seq, (flags, body[8..].to_vec()));
        }
        let n = next.get_or_insert(seq);
        while let Some((flags, d)) = early.remove(n) {
            *n = n.wrapping_add(1);
            part.extend_from_slice(if part.is_empty() { &d[1..] } else { &d });
            if flags & 1 == 1 {
                return Ok(Some((0, std::mem::take(part))));
            }
        }
        Ok(None)
    }

    fn run(&mut self) -> Result<(), String> {
        let mut b = [0u8; 2048];
        let init = loop {
            if self.s.stop.load(SeqCst) {
                return Err("stopped".into());
            }
            let Ok((n, from)) = self.u.recv_from(&mut b) else { continue };
            if n == 33 && b[0] == 0 && b[13] == 1 {
                self.to = Some(from);
                break b[17..n].to_vec();
            }
        };
        self.tag = u32::from_be_bytes(init[..4].try_into().unwrap());
        let their_seq = u32::from_be_bytes(init[12..16].try_into().unwrap());
        let mut ack = self.mine.to_be_bytes().to_vec();
        ack.extend(0x19000u32.to_be_bytes());
        ack.extend([0, 0x64, 0, 0x64]);
        ack.extend(self.mine.to_be_bytes());
        ack.extend([0x5a; 32]);
        self.control(2, 0, &ack);
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if Instant::now() > end {
                return Err("no cookie came".into());
            }
            let Ok((n, _)) = self.u.recv_from(&mut b) else { continue };
            if n == 49 && b[13] == 0xa && b[17..49] == [0x5a; 32] {
                break;
            }
        }
        self.control(0xb, 0, &[]);
        let (mut part, mut next, mut early) = (Vec::new(), Some(their_seq), BTreeMap::new());
        let big = loop {
            if Instant::now() > end {
                return Err("no BIG came".into());
            }
            if let Some((0, m)) = self.recv(&mut part, &mut next, &mut early)? {
                break m;
            }
        };
        let f = proto::fields(&big).map_err(|e| e.to_string())?;
        if get_u(&f, 1) != Some(kind::BIG) {
            return Err("the first message is not BIG".into());
        }
        let f = proto::fields(get_bytes(&f, 2).unwrap_or_default()).map_err(|e| e.to_string())?;
        let (brt, amb) = self.keys.lock().unwrap().ok_or("a stream without a session")?;
        let mut spec = base64::engine::general_purpose::STANDARD.decode(get_bytes(&f, 3).unwrap_or_default()).map_err(|e| e.to_string())?;
        let stream = auth_encrypt(&brt, &amb, 0, &vec![0u8; spec.len()]);
        for (b, k) in spec.iter_mut().zip(stream) {
            *b ^= k;
        }
        let spec = String::from_utf8(spec).map_err(|_| "the launch spec does not decrypt")?;
        let j: serde_json::Value = serde_json::from_str(spec.trim_end_matches('\0')).map_err(|e| e.to_string())?;
        *self.s.seen.launch.lock().unwrap() = spec;
        let hk: [u8; 16] = base64::engine::general_purpose::STANDARD.decode(j["handshakeKey"].as_str().unwrap_or("")).ok().and_then(|v| v.try_into().ok()).ok_or("no handshake key")?;
        let res = &j["streamResolutions"][0];
        let (w, h, fps) = (res["resolution"]["width"].as_u64().unwrap(), res["resolution"]["height"].as_u64().unwrap(), res["maxFps"].as_u64().unwrap() as u32);
        let kbps = j["network"]["bwKbpsSent"].as_u64().unwrap() as u32;
        let ecdh = Ecdh::new().map_err(|e| e.to_string())?;
        let secret = ecdh.derive(get_bytes(&f, 5).unwrap_or_default(), get_bytes(&f, 6).unwrap_or_default(), &hk).map_err(|e| e.to_string())?;
        let (key, sig) = ecdh.public_key_and_sig(&hk);
        let mut p = Vec::new();
        put_u(&mut p, 3, 1);
        put_u(&mut p, 4, 1);
        put(&mut p, 8, &key);
        put(&mut p, 9, &sig);
        let mut m = Vec::new();
        put_u(&mut m, 1, kind::BANG);
        put(&mut m, 3, &p);
        self.data(0, &m);
        self.local = Some(GkCrypt::new(3, &hk, &secret));
        self.remote = Some(GkCrypt::new(2, &hk, &secret));
        let mut r = Vec::new();
        put_u(&mut r, 1, w);
        put_u(&mut r, 2, h);
        put(&mut r, 3, HEADER);
        let mut p = Vec::new();
        put(&mut p, 1, &r);
        put(&mut p, 2, &crate::rp_stream::AudioHeader::default_bytes());
        let mut m = Vec::new();
        put_u(&mut m, 1, kind::STREAMINFO);
        put(&mut m, 15, &p);
        self.data(0, &m);
        self.stream(kbps, fps, &mut part, &mut next, &mut early)
    }

    fn stream(&mut self, kbps: u32, fps: u32, part: &mut Vec<u8>, next: &mut Option<u32>, early: &mut BTreeMap<u32, (u8, Vec<u8>)>) -> Result<(), String> {
        self.u.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let _long = Restore(self.u);
        let began = Instant::now();
        let mut heard = Instant::now();
        let (mut n, mut packet, mut sound, mut key, mut rng) = (0u32, 0u16, 0u16, true, 0x9e37_79b9u32);
        let mut ready = false;
        // The first frame it was told is lost, until the picture is repaired.
        let mut lost: Option<u16> = None;
        while !self.s.stop.load(SeqCst) {
            if heard.elapsed() > Duration::from_secs(3) {
                return Err("nothing was heard for 3 s".into());
            }
            if let Some((k, m)) = self.recv(part, next, early)? {
                heard = Instant::now();
                match k {
                    0 => {
                        let f = proto::fields(&m).map_err(|e| e.to_string())?;
                        let kind = get_u(&f, 1).unwrap_or(99);
                        self.s.seen.messages.lock().unwrap().push(kind);
                        match kind {
                            kind::STREAMINFOACK => ready = true,
                            kind::IDRREQUEST => key = true,
                            kind::CORRUPTFRAME => {
                                let p = get_bytes(&f, 6).and_then(|b| proto::fields(b).ok()).unwrap_or_default();
                                let range = (get_u(&p, 1).unwrap_or(0) as u16, get_u(&p, 2).unwrap_or(0) as u16);
                                self.s.seen.lost.lock().unwrap().push(range);
                                if !self.s.o.no_repairs {
                                    lost.get_or_insert(range.0);
                                }
                            }
                            kind::DISCONNECT => return Ok(()),
                            _ => {}
                        }
                    }
                    1 | 6 => {
                        let mut v = self.s.seen.feedback.lock().unwrap();
                        v.push((k, m));
                    }
                    _ => {}
                }
            }
            if !ready {
                continue;
            }
            let ms = began.elapsed().as_millis() as u64;
            // Sound: 10 ms each, with the two frames before it again.
            while u64::from(sound) * 10 < ms {
                let mut d = Vec::new();
                for f in [sound, sound.wrapping_sub(2), sound.wrapping_sub(1)] {
                    d.extend([(f >> 8) as u8, f as u8]);
                    d.extend([f as u8; 38]);
                }
                let p = self.av(false, sound, sound, 2 << 16 | 40 << 8 | 2 << 4 | 1, 5, &[0, 0], &d);
                let _ = self.u.send_to(&p, self.to.unwrap());
                sound += 1;
                if sound % 50 == 0 {
                    self.data(7, &[0, sound as u8, 9]);
                }
            }
            if u64::from(n) * 1000 / u64::from(fps) > ms {
                continue;
            }
            if self.s.o.quit_after == Some(u64::from(n)) {
                self.data(0, &proto::disconnect("Server shutting down"));
                return Ok(());
            }
            // A repair is built on the last picture before the lost ones, if that is not too old.
            let back = lost.take().map(|first| (n as u16).wrapping_sub(first)).filter(|b| !key && (1..=15).contains(b));
            let au = match back {
                Some(b) => repair(n, u32::from(b), picture_size(n, false, kbps, fps)),
                None => picture(n, key, picture_size(n, key, kbps, fps)),
            };
            key = false;
            const UNIT: usize = 1300;
            let mut units: Vec<Vec<u8>> = au.chunks(UNIT - 2).map(|c| {
                let pad = UNIT - 2 - c.len();
                [&(pad as u16).to_be_bytes()[..], c].concat()
            }).collect();
            let k = units.len();
            let extra = k.div_ceil(5).max(1);
            for i in 0..extra {
                let mut u = vec![0u8; UNIT];
                for (j, s) in units[..k].iter().enumerate() {
                    let c = gf_inv((i ^ (extra + j)) as u8);
                    for (o, b) in u.iter_mut().zip(s) {
                        *o ^= gf_mul(c, *b);
                    }
                }
                units.push(u);
            }
            let total = units.len();
            for (i, u) in units.iter().enumerate() {
                let p = self.av(true, packet, n as u16, (i as u32) << 21 | (total as u32 - 1) << 10 | extra as u32, 0, &[0, 0, 0], u);
                packet = packet.wrapping_add(1);
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                if rng % 100 >= self.s.o.loss {
                    let _ = self.u.send_to(&p, self.to.unwrap());
                }
            }
            n += 1;
            self.s.seen.frames.store(u64::from(n), SeqCst);
        }
        Ok(())
    }
}

struct Restore<'a>(&'a UdpSocket);
impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let _ = self.0.set_read_timeout(Some(Duration::from_millis(100)));
    }
}

/// A Switch without a screen: checks what it is given.
#[derive(Default)]
pub struct Bench {
    /// What was asked for, which the pictures' sizes must fit.
    pub kbps: AtomicU32,
    pub fps: u32,
    pub opened: Mutex<Vec<(bool, u32, u32, bool)>>,
    /// How smaller pictures were to be enlarged, as last asked (`Settings::sharp_level`).
    pub sharp: AtomicU32,
    pub pictures: Mutex<Vec<(u32, bool)>>,
    /// The repairs among them: the picture, and the one it is built on.
    pub repairs: Mutex<Vec<(u32, u32)>>,
    pub damaged: Mutex<Vec<String>>,
    pub sounds: Mutex<Vec<Option<u16>>>,
    pub audio: Mutex<Option<(u32, u32, u32)>>,
    pub started: Mutex<Option<Instant>>,
    pub rumbles: Mutex<Vec<(u8, u8)>>,
    pub pad: Mutex<Pad>,
    /// Takes this long for a picture.
    pub slow_ms: AtomicU32,
    pub blind: AtomicBool,
    /// A clip's pictures are being decoded: VP9 or H.264, and their size.
    pub clip: Mutex<Option<(bool, u32, u32)>>,
    /// Of clips so far: pictures, key pictures among them, and packets of sound.
    pub clip_seen: Mutex<(u64, u64, u64)>,
    /// The last clip's AAC sound, as it was opened; and what was cut off its pictures.
    pub clip_aac: Mutex<Option<(u32, u32, usize)>>,
    pub clip_cut: Mutex<(u32, u32)>,
    /// The last clip that was decoded on the processor: its size, and whether it was in HDR.
    pub clip_soft: Mutex<Option<(u32, u32, bool)>>,
    /// There is no decoder on the processor.
    pub no_soft: AtomicBool,
}

impl Bench {
    pub fn new(kbps: u32, fps: u32) -> Arc<Self> {
        Arc::new(Bench { kbps: kbps.into(), fps, ..Default::default() })
    }
}

impl Machine for Bench {
    fn video_open(&self, hevc: bool, w: u32, h: u32, compatible: bool) -> bool {
        *self.clip.lock().unwrap() = None;
        self.opened.lock().unwrap().push((hevc, w, h, compatible));
        true
    }
    fn clip_open(&self, vp9: bool, w: u32, h: u32) -> bool {
        *self.clip.lock().unwrap() = Some((vp9, w, h));
        true
    }
    fn clip_open_soft(&self, w: u32, h: u32, hdr: bool) -> Option<u32> {
        if self.no_soft.load(SeqCst) {
            return None;
        }
        *self.clip.lock().unwrap() = Some((true, w, h));
        *self.clip_soft.lock().unwrap() = Some((w, h, hdr));
        // As a Switch does it: three threads, two pictures held.
        Some(2)
    }
    fn clip_crop(&self, right: u32, bottom: u32) {
        *self.clip_cut.lock().unwrap() = (right, bottom);
    }
    fn clip_sound(&self, rate: u32, channels: u32, config: &[u8]) -> bool {
        *self.clip_aac.lock().unwrap() = Some((rate, channels, config.len()));
        *self.started.lock().unwrap() = None;
        self.sounds.lock().unwrap().clear();
        true
    }
    fn sharp(&self, level: u8) {
        self.sharp.store(level.into(), SeqCst);
    }
    fn video(&self, au: &[u8]) -> Result<u32, i32> {
        if self.blind.load(SeqCst) {
            return Err(-1);
        }
        std::thread::sleep(Duration::from_millis(self.slow_ms.load(SeqCst).into()));
        if let Some((vp9, ..)) = *self.clip.lock().unwrap() {
            // A clip's pictures are real ones: all that is looked at here is how each begins.
            let key = if vp9 { au.first().is_some_and(|b| b >> 6 == 2 && b & 0x04 == 0 && b & 0x08 == 0) } else { au.windows(5).take(64).any(|w| w[..4] == [0, 0, 0, 1] && w[4] & 31 == 7) };
            let fits = if vp9 { au.first().is_some_and(|b| b >> 6 == 2) } else { au.starts_with(&[0, 0, 0, 1]) };
            if !fits {
                self.damaged.lock().unwrap().push(format!("a clip's picture begins with {:02x?}", &au[..au.len().min(6)]));
            }
            let mut seen = self.clip_seen.lock().unwrap();
            (seen.0, seen.1) = (seen.0 + 1, seen.1 + u64::from(key));
            return Ok(1);
        }
        if self.pictures.lock().unwrap().is_empty() && !au.starts_with(HEADER) {
            self.damaged.lock().unwrap().push("the first picture came without the header".into());
        }
        match check_picture(au, self.kbps.load(SeqCst), self.fps) {
            Ok((n, key, on)) => {
                self.pictures.lock().unwrap().push((n, key));
                if let Some(on) = on {
                    self.repairs.lock().unwrap().push((n, on));
                }
            }
            Err(e) => self.damaged.lock().unwrap().push(e),
        }
        Ok(1)
    }
    fn video_close(&self) {}
    fn audio_open(&self, rate: u32, channels: u32, frame: u32) -> bool {
        *self.audio.lock().unwrap() = Some((rate, channels, frame));
        if self.clip.lock().unwrap().is_some() {
            *self.started.lock().unwrap() = None;
            self.sounds.lock().unwrap().clear();
        }
        true
    }
    fn audio(&self, p: Option<&[u8]>) {
        self.started.lock().unwrap().get_or_insert_with(Instant::now);
        if self.clip.lock().unwrap().is_some() {
            // A clip's sound packets are 20 ms each, twice Remote Play's: counted as two.
            self.clip_seen.lock().unwrap().2 += 1;
            self.sounds.lock().unwrap().extend([None, None]);
            return;
        }
        self.sounds.lock().unwrap().push(p.map(|p| u16::from_be_bytes([p[0], p[1]])));
    }
    fn audio_queued(&self) -> u32 {
        let given = self.sounds.lock().unwrap().len() as u32;
        let heard = self.started.lock().unwrap().map_or(0, |t| t.elapsed().as_millis() as u32 / 10);
        if heard > given {
            // The speakers ran dry: time stood still.
            *self.started.lock().unwrap() = Some(Instant::now() - Duration::from_millis(u64::from(given) * 10));
        }
        let left = given.saturating_sub(heard);
        // In buffers, as the Switch counts them: a clip's hold 20 ms each.
        if self.clip.lock().unwrap().is_some() {
            left.div_ceil(2)
        } else {
            left
        }
    }
    fn audio_close(&self) {}
    fn pad(&self) -> Pad {
        *self.pad.lock().unwrap()
    }
    fn rumble(&self, l: u8, r: u8) {
        self.rumbles.lock().unwrap().push((l, r));
    }
}

// ---- GitHub, for updates

/// An NSP as `tools/make_nsp.py` lays it out, with noise for contents: two parts and the list.
pub fn small_nsp(size: usize) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let part = |seed: u32, n: usize| {
        let mut x = seed;
        (0..n).map(|_| { x = x.wrapping_mul(1_103_515_245).wrapping_add(12345); (x >> 16) as u8 }).collect::<Vec<u8>>()
    };
    let parts = [(part(1, size), ".nca"), (part(2, size / 10), ".nca"), (part(3, 3000), ".cnmt.nca")];
    let (mut table, mut names, mut data) = (Vec::new(), Vec::new(), Vec::new());
    for (b, end) in &parts {
        table.extend((data.len() as u64).to_le_bytes());
        table.extend((b.len() as u64).to_le_bytes());
        table.extend((names.len() as u64).to_le_bytes());
        names.extend(Sha256::digest(b)[..16].iter().flat_map(|b| format!("{b:02x}").into_bytes()));
        names.extend(format!("{end}\0").into_bytes());
        data.extend(b);
    }
    let mut out = b"PFS0".to_vec();
    out.extend(3u32.to_le_bytes());
    out.extend((names.len() as u64).to_le_bytes());
    [out, table, names, data].concat()
}

/// Serves two small cheat lists and their files from this computer, laid out as the community's
/// are on GitHub, and answers with the address of their folder. The third list is missing.
pub fn cheat_lists() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}/", l.local_addr().unwrap());
    let file = |game: &str, id: &str, mods: &[&str]| {
        let mods: Vec<String> = mods.iter().map(|m| format!(r#"{{"name":"{m}","type":"checkbox","memory":[{{"offset":"1A2B3C","on":"90","off":"74"}}]}}"#)).collect();
        format!(r#"{{"name":"{game}","id":"{id}","version":"01.00","process":"eboot.bin","mods":[{}]}}"#, mods.join(","))
    };
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut head = Vec::new();
            let mut b = [0u8; 1024];
            while !head.ends_with(b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(n) if n > 0 => head.extend(&b[..n]),
                    _ => break,
                }
            }
            let path = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap_or("").to_string();
            let body = match path.as_str() {
                "/json.txt" => "# test list\nPPSA05678_01.02.json=Moon Garden\nPPSA01234_01.00.json=Star Courier\nCUSA00900_01.10.json=Harbor Lights\nCUSA00901_01.00.json=Damaged File\n../evil.json=Bad Name\n".to_string(),
                "/shn.txt" => "CUSA00900_01.10.shn=Harbor Lights\n".to_string(),
                "/json/PPSA05678_01.02.json" => file("Moon Garden", "PPSA05678", &["Endless water", "All seeds"]),
                "/json/CUSA00900_01.10.json" => file("Harbor Lights", "CUSA00900", &["Full tank"]),
                "/json/CUSA00901_01.00.json" => "<html>not a cheat file</html>".to_string(),
                _ => {
                    let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
                    continue;
                }
            };
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    at
}

/// Serves one release with `file` in it from this computer, and answers with the address to ask.
/// `how`: `chunked`, or what goes wrong: `damaged`, `short`, `long`; `slow` takes its time.
pub fn releases(version: &str, file: Vec<u8>, how: &str) -> String {
    use sha2::{Digest, Sha256};
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let digest: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
    let asset = |name: &str| format!(r#"{{"name":"{name}","size":{},"digest":"sha256:{digest}","browser_download_url":"{at}/go"}}"#, file.len());
    let json = format!(r#"{{"tag_name":"v{version}","assets":[{},{}]}}"#, asset("ps5upload.nro"), asset("PS5Upload.nsp"));
    let (how, mut file, ask) = (how.to_string(), file, format!("{at}/latest"));
    match how.as_str() {
        "damaged" => file[1000] ^= 1,
        "long" => file.push(0),
        _ => {}
    }
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut head = Vec::new();
            let mut b = [0u8; 1024];
            while !head.ends_with(b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(n) if n > 0 => head.extend(&b[..n]),
                    _ => break,
                }
            }
            let path = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap_or("").to_string();
            let body: &[u8] = match path.as_str() {
                // As GitHub does: the file is somewhere else.
                "/go" => {
                    let _ = s.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {at}/file\r\nContent-Length: 0\r\n\r\n").as_bytes());
                    continue;
                }
                "/file" => &file,
                _ => json.as_bytes(),
            };
            let _ = if how == "chunked" {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
                for c in body.chunks(7001) {
                    let _ = s.write_all(&[format!("{:x}\r\n", c.len()).as_bytes(), c, b"\r\n"].concat());
                }
                s.write_all(b"0\r\n\r\n")
            } else {
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len()).as_bytes());
                let body = if how == "short" && path == "/file" { &body[..body.len() / 2] } else { body };
                body.chunks(100_000).try_for_each(|c| {
                    if how == "slow" && path == "/file" {
                        std::thread::sleep(Duration::from_millis(12));
                    }
                    s.write_all(c)
                })
            };
        }
    });
    ask
}
