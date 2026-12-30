//! `fakeps5 <root> <state> [--helper] [--port N] [--loader-port N]`
//!
//! Plays a console: a loader that takes a helper image (checking its trust slot, as the real
//! helper does at start) and then runs the "helper", ps5upload's own server code.
use std::ffi::CString;
use std::io::Read;
use std::os::raw::{c_char, c_int};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

mod more;

extern "C" {
    fn fake_setup(vols: *const c_char, code: *const c_char, pairing_s: u32, key: *const u8, token: *const u8) -> c_int;
    fn fake_root_is_slash();
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex<const N: usize>(s: &str) -> [u8; N] {
    std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
}

fn helper(root: &Path, state: &Path, port: u16, launch: Option<(String, String)>) -> ! {
    use ps5upload_ctest::{ffi, mgmt_fs};
    let c = |s: &str| CString::new(s).unwrap();
    for d in ["data", "mnt/usb0", "mnt/ext1"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::create_dir_all(state.join("jobs")).unwrap();
    more::set(root, state);
    let peers = state.join("peers");
    let vol = |p: &str, fs: &str, total: u64, free: u64| {
        format!(r#"{{"path":"{}/{p}","mount_from":"/dev/x","fs_type":"{fs}","total_bytes":{total},"free_bytes":{free},"writable":true,"is_placeholder":false}}"#, root.display().to_string().trim_end_matches('/'))
    };
    let vols = format!(r#"{{"volumes":[{},{},{}]}}"#, vol("data", "nullfs", 848_000_000_000, 301_000_000_000),
        vol("mnt/ext1", "bfs", 1_000_000_000_000, 742_000_000_000), vol("mnt/usb0", "exfatfs", 256_000_000_000, 90_500_000_000));
    let known = std::fs::read_to_string(&peers).map_or(false, |t| !t.trim().is_empty());
    if let Some((key, _)) = &launch {
        ava1::peers::PeerStore::load(&peers).unwrap().add(unhex(key), "launcher").unwrap();
    }
    assert_eq!(mgmt_fs::install(root), 0);
    let l = launch.map(|(k, t)| (unhex::<32>(&k), unhex::<16>(&t)));
    let (k, t) = l.as_ref().map_or((std::ptr::null(), std::ptr::null()), |(k, t)| (k.as_ptr(), t.as_ptr()));
    let window = if known || l.is_some() { 0 } else { 600 };
    let code = state.join("code");
    let _ = std::fs::remove_file(&code);
    unsafe {
        assert_eq!(fake_setup(c(&vols).as_ptr(), c(code.to_str().unwrap()).as_ptr(), window, k, t), 0);
        if root == Path::new("/") {
            fake_root_is_slash();
        }
        let rc = ffi::ava1_test_server_start_data([0x42u8; 32].as_ptr(), c(peers.to_str().unwrap()).as_ptr(),
            c(state.join("jobs").to_str().unwrap()).as_ptr(), 2000, 12000, 10000, 0, port, 0);
        assert!(rc > 0, "the server did not start: {rc}");
        eprintln!("fakeps5: helper up on {rc}");
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let opt = |n: &str| a.iter().position(|x| x == n).and_then(|i| a.get(i + 1).cloned());
    std::fs::create_dir_all(&a[1]).unwrap();
    std::fs::create_dir_all(&a[2]).unwrap();
    let (root, state) = (PathBuf::from(&a[1]).canonicalize().unwrap(), PathBuf::from(&a[2]).canonicalize().unwrap());
    let port: u16 = opt("--port").map_or(9120, |p| p.parse().unwrap());
    if a.iter().any(|x| x == "--run") {
        helper(&root, &state, port, opt("--key").zip(opt("--token")));
    }
    let spawn = |more: &[String]| -> Child {
        Command::new(&a[0]).args([root.to_str().unwrap(), state.to_str().unwrap(), "--run", "--port", &port.to_string()])
            .args(more).spawn().unwrap()
    };
    let mut child = a.iter().any(|x| x == "--helper").then(|| spawn(&[]));
    let lp: u16 = opt("--loader-port").map_or(9021, |p| p.parse().unwrap());
    let l = std::net::TcpListener::bind(("127.0.0.1", lp)).unwrap();
    eprintln!("fakeps5: loader up on {lp}");
    for s in l.incoming() {
        let mut elf = Vec::new();
        match s.and_then(|mut s| s.read_to_end(&mut elf)) {
            Ok(n) if n > 4 && elf.starts_with(b"\x7fELF") => {
                eprintln!("fakeps5: loader got {n} bytes");
                if let Some(mut c) = child.take() {
                    // A console runs whatever it is sent: two helpers would fight for the port.
                    match c.try_wait() {
                        Ok(Some(_)) => {}
                        _ => eprintln!("fakeps5: ERROR the old helper is still running"),
                    }
                    let _ = c.kill();
                    let _ = c.wait();
                }
                let mut more = Vec::new();
                if let (Some(k), Some(t)) = (ava1::trust::read(&elf), ava1::trust::read_token(&elf)) {
                    more = vec!["--key".into(), hex(&k), "--token".into(), hex(&t)];
                }
                child = Some(spawn(&more));
            }
            Ok(n) => eprintln!("fakeps5: loader got {n} bytes that are no program"),
            Err(e) => eprintln!("fakeps5: loader: {e}"),
        }
    }
}
