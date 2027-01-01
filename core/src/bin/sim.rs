//! The app without a Switch: reads a script, writes pictures. `sim <dir> <elf> <out> <font>...`
//! Lines: `press A [n]`, `tap x y`, `hold x y`, `drag x y x2 y2`, `text words`, `notext`,
//! `settle`, `wait ms`, `mark` and `within ms`, `free` (no dialog is open), `until text` (a dialog or a toast holding it), `code file`, `shown title` (that dialog is on the screen), `shot name`.
#[cfg(ps5nx_loop)]
extern "C" {
    fn ps5nx_test_sleep();
}

#[cfg(not(target_os = "horizon"))]
fn main() {
    use ps5nx_core::{app::*, client::*, gfx::*, play::Pad, portal::Scene, standin, view};
    use std::io::Write;
    use std::time::{Duration, Instant};
    let a: Vec<String> = std::env::args().collect();
    // PS5NX_RELEASE=0.9.0: the newest version on offer, `slow` or `damaged` after a colon.
    let a_release = || {
        let r = std::env::var("PS5NX_RELEASE").unwrap_or("9.0.0:slow".into());
        let (v, how) = r.split_once(':').unwrap_or((&r, ""));
        standin::releases(v, standin::small_nsp(20_000_000), how)
    };
    let port: u16 = std::env::var("PS5NX_PORT").map_or(9120, |p| p.parse().unwrap());
    let cfg = Config { dir: a[1].clone().into(), elf: a[2].clone().into(), name: "Nintendo Switch".into(), helper_port: port, loader_port: port + 2, releases: a_release() };
    let fonts = a[4..].iter().map(|f| &*std::fs::read(f).unwrap().leak()).collect();
    let (c, rx) = Client::new(cfg).unwrap();
    let bench = standin::Bench::new(10_000, 60);
    let mut ps5: Option<standin::Console> = None;
    // PS5NX_CHEAT_LISTS=1: the community's cheat lists come from this computer, not from GitHub.
    if std::env::var_os("PS5NX_CHEAT_LISTS").is_some() {
        ps5nx_core::cheats::test_lists(standin::cheat_lists());
    }
    let mut app = App::new(c, rx, std::env::var("LIGHT").is_ok(), bench.clone());
    // PS5NX_LANG=es: the whole tour in Spanish, and what the table does not know is listed at the end.
    if std::env::var("PS5NX_LANG").is_ok_and(|l| l == "es") {
        ps5nx_core::lang::set(ps5nx_core::lang::Lang::Spanish);
        ps5nx_core::lang::note_misses();
    }
    let mut cv = Canvas::new(Fonts::new(fonts));
    let t0 = Instant::now();
    // The dialog on the screen, which must be the one the app has open.
    let on_screen = std::cell::RefCell::new(None);
    let docked = std::cell::Cell::new(false);
    let slowest = std::cell::RefCell::new((0u128, String::new()));
    let now_at = std::cell::RefCell::new(String::new());
    let mut mark = Instant::now();
    let step = |app: &mut App, cv: &mut Canvas, down: u32, touch: Option<(f32, f32)>| {
        // What the session asked for, which may be the away settings; before one, what it would.
        let mbps = app.asked().map_or_else(|| (!app.in_game()).then(|| app.saved_play.video(docked.get()).mbps), |v| Some(v.mbps));
        if let Some(m) = mbps {
            bench.kbps.store(m * 1000, std::sync::atomic::Ordering::SeqCst);
        }
        let began = Instant::now();
        let f = app.update(Input { down, touch, docked: docked.get(), ms: t0.elapsed().as_millis() as u64 + 1000 });
        if f & DRAW != 0 {
            view::draw(app, cv);
            *on_screen.borrow_mut() = app.dialog.as_ref().map(|d| d.title.clone());
        }
        // A screen that does not answer the buttons is a frozen Switch to its owner.
        let took = began.elapsed().as_millis();
        if took > slowest.borrow().0 {
            *slowest.borrow_mut() = (took, now_at.borrow().clone());
        }
        std::thread::sleep(Duration::from_millis(8));
        f
    };
    let keys = [("A", key::A), ("B", key::B), ("X", key::X), ("Y", key::Y), ("L", key::L), ("R", key::R), ("ZL", key::ZL), ("ZR", key::ZR), ("UP", key::UP), ("DOWN", key::DOWN), ("LEFT", key::LEFT), ("RIGHT", key::RIGHT), ("PLUS", key::PLUS), ("MINUS", key::MINUS)];
    let mut quit = false;
    for line in std::io::stdin().lines().map(Result::unwrap) {
        let (op, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let n: Vec<f32> = rest.split(' ').filter_map(|v| v.parse().ok()).collect();
        *now_at.borrow_mut() = line.clone();
        match op {
            // The network side stops answering, as when the system's network service holds it.
            "jam" => app.client.inner.later(|_, rt| (0..3).for_each(|_| drop(rt.spawn(async { std::thread::sleep(Duration::from_secs(40)) })))),
            // `sleep 7`: the Switch sleeps for so many seconds. Nothing of the app runs, and (with the
            // Switch's own loop) the network side's wake-up socket is dead when it wakes.
            "sleep" => {
                #[cfg(ps5nx_loop)]
                unsafe {
                    ps5nx_test_sleep()
                };
                // A child that only stops us, waits and lets us go on (there is no shell in here).
                unsafe {
                    let me = libc::getpid();
                    let child = libc::fork();
                    if child == 0 {
                        libc::kill(me, libc::SIGSTOP);
                        libc::sleep(n[0] as u32);
                        libc::kill(me, libc::SIGCONT);
                        libc::_exit(0);
                    }
                    assert!(child > 0 && libc::waitpid(child, std::ptr::null_mut(), 0) == child, "{line}");
                }
            }
            // The dead socket was replaced (only the Switch's loop has one).
            "mended" => assert!(!cfg!(ps5nx_loop) || mended() > 0, "{line}"),
            // `mark`, then `within 1500`: no more than so many ms went by since.
            "mark" => mark = Instant::now(),
            "within" => {
                let took = mark.elapsed().as_millis();
                eprintln!("{took} ms since the mark");
                assert!(took <= n[0] as u128, "{line}: it took {took} ms");
            }
            // No dialog is open: the buttons are the person's again.
            "free" => {
                let end = Instant::now() + Duration::from_secs(n.first().map_or(25.0, |n| *n) as u64);
                while app.dialog.is_some() {
                    step(&mut app, &mut cv, 0, None);
                    assert!(Instant::now() < end, "never free: {line}; showing: {:?}", app.dialog.as_ref().map(|d| (&d.title, &d.text)));
                }
            }
            "" | "#" => {}
            "press" => {
                let k = keys.iter().find(|k| Some(k.0) == rest.split(' ').next()).expect("a key").1;
                for _ in 0..n.first().map_or(1, |n| *n as u32) {
                    quit |= step(&mut app, &mut cv, k, None) & QUIT != 0;
                }
            }
            "tap" | "hold" => {
                let end = Instant::now() + Duration::from_millis(if op == "tap" { 40 } else { 700 });
                while Instant::now() < end {
                    step(&mut app, &mut cv, 0, Some((n[0], n[1])));
                }
                step(&mut app, &mut cv, 0, None);
            }
            "drag" => {
                for i in 0..=20 {
                    let f = i as f32 / 20.0;
                    step(&mut app, &mut cv, 0, Some((n[0] + (n[2] - n[0]) * f, n[1] + (n[3] - n[1]) * f)));
                }
                step(&mut app, &mut cv, 0, None);
            }
            "text" | "notext" | "code" => {
                step(&mut app, &mut cv, 0, None);
                let k = app.keyboard().unwrap_or_else(|| panic!("no keyboard was asked for: {line}"));
                eprintln!("keyboard: {} [{}] kind {} max {}", k.title, k.initial, k.kind, k.max);
                app.typed(match op {
                    "text" => Some(rest.to_string()),
                    "code" => Some(std::fs::read_to_string(rest).unwrap()),
                    _ => None,
                });
            }
            "wait" => {
                let end = Instant::now() + Duration::from_millis(n[0] as u64);
                while Instant::now() < end {
                    step(&mut app, &mut cv, 0, None);
                }
            }
            "settle" | "until" => {
                let end = Instant::now() + Duration::from_secs(25);
                loop {
                    step(&mut app, &mut cv, 0, None);
                    let shown = app.dialog.iter().map(|d| format!("{} {}", d.title, d.text)).chain(app.toast.iter().map(|t| t.0.clone())).collect::<Vec<_>>().join(" ");
                    if if op == "settle" { app.idle() } else { shown.contains(rest) } {
                        break;
                    }
                    assert!(Instant::now() < end, "never came: {line}; showing: {shown}");
                }
            }
            // A PS5 with Remote Play: `ps5 [ip=127.0.0.1] [asleep] [passcode=1234] [quit=300]`, `ps5 off`.
            "ps5" => {
                ps5 = None;
                let get = |k: &str| rest.split(' ').find_map(|w| w.strip_prefix(k)).map(String::from);
                let o = standin::Options { asleep: rest.contains("asleep"), passcode: get("passcode="), quit_after: get("quit=").map(|n| n.parse().unwrap()), ..Default::default() };
                if rest != "off" {
                    ps5 = Some(standin::Console::start(&get("ip=").unwrap_or("127.0.0.1".into()), o));
                }
            }
            // Holds buttons on the controller as the game sees it.
            "pad" => {
                let b = rest.split(' ').filter_map(|w| keys.iter().find(|k| k.0 == w)).fold(0, |n, k| n | k.1);
                *bench.pad.lock().unwrap() = Pad { buttons: b, ..Default::default() };
            }
            "game" => {
                let end = Instant::now() + Duration::from_secs(25);
                while app.in_game() != (rest == "on") {
                    step(&mut app, &mut cv, 0, None);
                    assert!(Instant::now() < end, "never came: {line}; showing: {:?}", app.dialog.as_ref().map(|d| (&d.title, &d.text)));
                }
            }
            // The place as a second player: `seat 2` waits until this Switch is Player 2, `seat none` until it is nobody.
            "seat" => {
                let want = rest.parse::<u8>().ok();
                let end = Instant::now() + Duration::from_secs(25);
                loop {
                    step(&mut app, &mut cv, 0, None);
                    let now = app.seat().filter(|s| s.0 != 0 && !s.1).map(|s| s.0);
                    if now == want {
                        break;
                    }
                    assert!(Instant::now() < end, "never came: {line}; it is {:?}", app.seat());
                }
            }
            // What the PS5's extra controllers were sent (test/fakeps5/src/table.c) has a line that starts so: `pad2 pad 1 2000`.
            "pad2" => {
                let end = Instant::now() + Duration::from_secs(25);
                loop {
                    step(&mut app, &mut cv, 0, None);
                    let all = std::fs::read_to_string(std::env::var("PS5NX_PAD").unwrap()).unwrap_or_default();
                    if all.lines().any(|l| l.starts_with(rest)) {
                        break;
                    }
                    assert!(Instant::now() < end, "never came: {line}; the controllers got:\n{all}");
                }
            }
            // Remote Play's switches on the PS5: `rp 0 1` is off for all, `rp 1 0` off for its user.
            "rp" => std::fs::write(std::env::var("PS5NX_RP").unwrap(), rest).unwrap(),
            // Writes a file: `put /.x/state/game PPSA01234` (what the stand-in PS5 reads, see test/fakeps5/src/more.rs).
            "put" => {
                let (path, text) = rest.split_once(' ').unwrap_or((rest, ""));
                std::fs::write(path, text).unwrap();
            }
            "exists" => assert!(std::path::Path::new(rest).exists(), "{line}"),
            "gone" => assert!(!std::path::Path::new(rest).exists(), "{line}"),
            // How many saves the Saves tab lists: `saves 13`. How many backups one has: `backups PPSA01234 2`.
            "saves" => assert_eq!(app.saves.list.as_ref().and_then(|l| l.as_ref().ok()).map(Vec::len), Some(n[0] as usize), "{line}: {:?}", app.saves.list),
            "backups" => {
                let (title, _) = rest.split_once(' ').unwrap();
                let have: usize = app.saves.backups.iter().filter(|(k, _)| k.1 == title).map(|(_, v)| v.len()).sum();
                assert_eq!(have, n[0] as usize, "{line}: {:?}", app.saves.backups);
            }
            // The Cheats tab: `cheats 1` games listed, `found 3` search results, `cheat on Infinite fuel` in the open game.
            "cheats" => assert_eq!(app.cheats.titles.as_ref().and_then(|l| l.as_ref().ok()).map(Vec::len), Some(n[0] as usize), "{line}: {:?}", app.cheats.titles),
            "found" => {
                let have = app.cheats.find.as_ref().and_then(|f| f.found.as_ref()).and_then(|r| r.as_ref().ok()).map(Vec::len);
                assert_eq!(have, Some(n[0] as usize), "{line}: {:?}", app.cheats.find.as_ref().map(|f| &f.found));
            }
            // The Captures tab: `captures 23` shown in the grid, `thumbs 14` of them with a picture,
            // `picture 1280 720` open over the whole screen.
            "captures" => assert_eq!(app.shots.shown().len(), n[0] as usize, "{line}"),
            // `hidden 1`: clips in HDR that the list leaves out.
            "hidden" => assert_eq!(app.shots.hidden, n[0] as usize, "{line}"),
            // `lang spanish`: the language the app shows its text in.
            "lang" => assert_eq!(format!("{:?}", ps5nx_core::lang::get()).to_lowercase(), rest, "{line}"),
            // `named CUSA00900 Harbor Lights`: the name the captures of that game are shown under.
            "named" => {
                let (id, name) = rest.split_once(' ').unwrap();
                assert_eq!(app.shots.names.get(id).map(String::as_str), Some(name), "{line}: {:?}", app.shots.names);
            }
            "thumbs" => {
                let have = app.shots.thumbs.values().filter(|t| matches!(t, Thumb::Have(_))).count();
                assert_eq!(have, n[0] as usize, "{line}");
            }
            "picture" => {
                let size = app.shots.view.as_ref().and_then(|v| v.pic.as_ref()).and_then(|p| p.as_ref().ok()).map(|b| (b.w, b.h));
                assert_eq!(size, Some((n[0] as u32, n[1] as u32)), "{line}");
            }
            // Waits until the open clip is `opening`, `playing`, `paused`, `ended` or there is `none`.
            "clip" => {
                let end = Instant::now() + Duration::from_secs(25);
                loop {
                    step(&mut app, &mut cv, 0, None);
                    let now = match app.shots.view.as_ref().and_then(|v| v.play.as_ref()) {
                        None => "none",
                        Some(p) if p.paused() => "paused",
                        Some(p) => match p.state() {
                            ps5nx_core::clipplay::State::Opening => "opening",
                            ps5nx_core::clipplay::State::Playing => "playing",
                            ps5nx_core::clipplay::State::Ended => "ended",
                            ps5nx_core::clipplay::State::Failed(_) => "failed",
                        },
                    };
                    if now == rest {
                        break;
                    }
                    assert!(Instant::now() < end, "never came: {line}; it is {now}");
                }
            }
            // What the decoders got of clips so far, at least: `clipseen 120 4 180` pictures, key pictures, sound packets.
            "clipseen" => {
                let seen = *bench.clip_seen.lock().unwrap();
                eprintln!("clips so far: {seen:?}, cut {:?}, AAC {:?}", bench.clip_cut.lock().unwrap(), bench.clip_aac.lock().unwrap());
                assert!(seen.0 >= n[0] as u64 && seen.1 >= n[1] as u64 && seen.2 >= n[2] as u64, "{line}: {seen:?}");
            }
            // Where the open clip is, in ms, at least and at most: `clipat 0 1500`.
            "clipat" => {
                let at = app.shots.view.as_ref().and_then(|v| v.play.as_ref()).map(|p| p.at().0 as f32);
                assert!(at.is_some_and(|a| a >= n[0] && a <= n[1]), "{line}: {at:?}");
            }
            "cheat" => {
                let (on, name) = rest.split_once(' ').unwrap();
                let mods = app.cheats.open.as_ref().and_then(|g| g.mods.as_ref()).and_then(|r| r.as_ref().ok()).cloned().unwrap_or_default();
                assert_eq!(mods.iter().find(|m| m.name == name).map(|m| m.on), Some(on == "on"), "{line}: {mods:?}");
            }
            // A saved PS5 shows under this name, `saved Den`; or none does, `saved !Den`. `linked Den`: the connected one.
            "saved" => {
                let (want, name) = rest.strip_prefix('!').map_or((true, rest), |n| (false, n));
                assert_eq!(app.home.iter().any(|c| c.shown() == name), want, "{line}: {:?}", app.home);
            }
            // Waits until the first saved PS5's row says this: `presence Rest mode`.
            "presence" => {
                let end = Instant::now() + Duration::from_secs(25);
                loop {
                    step(&mut app, &mut cv, 0, None);
                    let now = app.home.first().and_then(|c| app.presence_words(&c.host)).map(|p| p.1);
                    if now == Some(rest) {
                        break;
                    }
                    assert!(Instant::now() < end, "never came: {line}; it says {now:?}");
                }
            }
            // The saved PS5 has another address at home now: `moved 127.0.0.1 192.0.2.1`.
            "moved" => {
                let (from, to) = rest.split_once(' ').unwrap();
                app.client.moved(from, to);
                app.home = app.client.inner.consoles();
            }
            // What the app says about the connected PS5 holds this, `about through Tailscale`; or not, `about !through`.
            "about" => {
                let (want, text) = rest.strip_prefix('!').map_or((true, rest), |t| (false, t));
                assert_eq!(app.about.contains(text), want, "{line}: {}", app.about);
            }
            "linked" => assert_eq!(app.linked.as_ref().map(|c| c.shown()), Some(rest), "{line}"),
            // A row of the Play tab with its value: `row Remote Play Off`.
            "row" => assert!(app.play_rows().iter().any(|r| format!("{} {}", r.0, r.2) == rest), "{line}: {:?}", app.play_rows()),
            // The Switch goes into the dock, or out of it: `dock on`, `dock off`.
            "dock" => docked.set(rest == "on"),
            // What the PS5 was last asked to send: `asked 1920 hevc 20000 2`, the last for how many times.
            "asked" => {
                let (l, n) = (ps5.as_ref().unwrap().seen.launch.lock().unwrap().clone(), ps5.as_ref().unwrap().seen.sessions.load(std::sync::atomic::Ordering::SeqCst));
                let w: Vec<&str> = rest.split(' ').collect();
                let all = [format!("\"width\":{}", w[0]), format!("\"videoCodec\":\"{}\"", w[1]), format!("\"bwKbpsSent\":{}", w[2])];
                assert!(all.iter().all(|a| l.contains(a)) && n.to_string() == w[3], "{line}: {n} times, {l}");
            }
            "pressed" => {
                let code: Vec<u8> = rest.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
                assert!(ps5.as_ref().unwrap().seen.feedback.lock().unwrap().iter().any(|(k, b)| *k == 1 && b.windows(code.len()).any(|w| w == code)), "{line}");
            }
            // Waits until the portal has been opening or closing for so much of its time.
            "portal" => {
                let (what, at) = rest.split_once(' ').unwrap();
                let at: f32 = at.parse().unwrap();
                let end = Instant::now() + Duration::from_secs(25);
                loop {
                    step(&mut app, &mut cv, 0, None);
                    match (app.scene(), what) {
                        (Some(Scene::Opening(p)), "opening") | (Some(Scene::Closing(p)), "closing") if p >= at => break,
                        (Some(Scene::Connecting), "connecting") => break,
                        _ => assert!(Instant::now() < end, "never came: {line}"),
                    }
                }
            }
            "shown" => assert_eq!(on_screen.borrow().as_deref(), Some(rest), "not on the screen: {line}"),
            "shot" => {
                step(&mut app, &mut cv, 0, None);
                std::fs::File::create(format!("{}/{rest}.png", a[3])).unwrap().write_all(&png(&cv.px)).unwrap();
            }
            "time" => {
                let t = Instant::now();
                for _ in 0..100 {
                    view::draw(&mut app, &mut cv);
                }
                eprintln!("a picture takes {:?}", t.elapsed() / 100);
            }
            _ => panic!("what is {line}?"),
        }
    }
    eprintln!("quit asked: {quit}");
    for m in ps5nx_core::lang::misses() {
        eprintln!("NOT IN SPANISH: {m}");
    }
    assert!(bench.damaged.lock().unwrap().is_empty(), "{:?}", bench.damaged);
    let silent = app.client.inner.alive.worst_network.load(std::sync::atomic::Ordering::Relaxed);
    let net_limit = std::env::var("PS5NX_SLOW_NET").map_or(1000, |v| v.parse().unwrap());
    eprintln!("longest silence of the network side: {silent} ms");
    // PS5NX_JAMMED: the script jammed the network side, which is then neither quick nor gone at the end.
    let jammed = std::env::var_os("PS5NX_JAMMED").is_some();
    assert!(jammed || silent <= net_limit, "the network side did not answer for {silent} ms");
    let closing = Instant::now();
    assert_eq!(app.close(), !jammed, "whether something of the network's was still running at the end");
    let (took, at) = slowest.into_inner();
    eprintln!("slowest screen update: {took} ms (at: {at}); closing took {} ms", closing.elapsed().as_millis());
    let limit = std::env::var("PS5NX_SLOW").map_or(250, |v| v.parse().unwrap());
    assert!(took <= limit, "the screen did not answer for {took} ms at: {at}");
    assert!(closing.elapsed().as_millis() <= if jammed { 12000 } else { 3000 }, "closing took {} ms", closing.elapsed().as_millis());
    if jammed {
        // As on the Switch: the threads that are left end with the process.
        std::process::exit(0);
    }

    fn png(px: &[u32]) -> Vec<u8> {
        let crc = |d: &[u8]| {
            !d.iter().fold(!0u32, |mut c, b| {
                c ^= u32::from(*b);
                for _ in 0..8 {
                    c = if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 };
                }
                c
            })
        };
        let mut raw = Vec::new();
        for (y, row) in px.chunks(W).enumerate() {
            raw.push(0);
            row.iter().enumerate().for_each(|(x, p)| {
                // Over the game: plain colours show through, as there is no game here.
                let (b, a) = (p.to_le_bytes(), 255 - (p >> 24));
                let (x, y) = ((x * 90 / W) as u32, (y * 70 / H) as u32);
                raw.extend([(b[0], 40 + x), (b[1], 60 + y), (b[2], 150 - y + x / 2)].map(|(c, g): (u8, u32)| c + (g * a / 255) as u8));
            });
        }
        // Stored blocks: no compression needed for a test picture.
        let mut z = vec![0x78, 1];
        let mut it = raw.chunks(65535).peekable();
        while let Some(b) = it.next() {
            z.push(u8::from(it.peek().is_none()));
            z.extend_from_slice(&(b.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
            z.extend_from_slice(b);
        }
        let (mut s1, mut s2) = (1u32, 0u32);
        for b in &raw {
            s1 = (s1 + u32::from(*b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        z.extend_from_slice(&(s2 << 16 | s1).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&(W as u32).to_be_bytes());
        ihdr.extend_from_slice(&(H as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        for (k, d) in [(b"IHDR", &ihdr), (b"IDAT", &z), (b"IEND", &Vec::new())] {
            out.extend_from_slice(&(d.len() as u32).to_be_bytes());
            let mut b = k.to_vec();
            b.extend_from_slice(d);
            out.extend_from_slice(&b);
            out.extend_from_slice(&crc(&b).to_be_bytes());
        }
        out
    }
}
#[cfg(target_os = "horizon")]
fn main() {}
