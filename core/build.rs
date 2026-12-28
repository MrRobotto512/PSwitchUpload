//! Builds the C tailnet core (`tailnet/`, from ps5upload) with Monocypher, BearSSL and lwIP
//! (`third_party/`) into one static library, for the Switch and for the Linux stand-in. The
//! compiler and its flags for the Switch are in `.cargo/config.toml`.

use std::path::{Path, PathBuf};

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("core/ sits in the repository").to_path_buf();
    let tn = root.join("tailnet");
    let third = root.join("third_party");
    let (mono, bearssl, lwip) = (third.join("monocypher"), third.join("bearssl"), third.join("lwip"));
    for p in [tn.join("include/tailnet.h"), mono.join("monocypher.c"), bearssl.join("inc/bearssl.h"), lwip.join("src/include/lwip/tcp.h")] {
        assert!(p.exists(), "missing {}", p.display());
    }
    let mut b = cc::Build::new();
    b.std("gnu11")
        .warnings(false)
        .opt_level(2)
        .include(tn.join("include"))
        .include(tn.join("src"))
        .include(tn.join("lwip-port"))
        .include(&mono)
        .include(bearssl.join("inc"))
        .include(bearssl.join("src"))
        .include(lwip.join("src/include"))
        // Entropy is injected into every TLS engine by the core (src/net.c, src/derp.c).
        .define("BR_USE_URANDOM", "0")
        .define("BR_USE_GETENTROPY", "0")
        // lwIP asserts abort(); a bad assert must not take the app down.
        .define("LWIP_NOASSERT", None)
        .define("_DEFAULT_SOURCE", None);
    // The Switch's wake channels (tailnet/src/os.c) on Linux too, where the Switch's loop runs
    // there (`--cfg ps5nx_loop`): the same code is what the tests run.
    println!("cargo:rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    if std::env::var("CARGO_ENCODED_RUSTFLAGS").is_ok_and(|f| f.contains("ps5nx_loop")) {
        b.define("TN_VWAKE", "1");
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for f in [
        "crypto.c", "json.c", "util.c", "keys.c", "net.c", "noise.c", "hpack.c", "wg.c", "disco.c", "ip.c", "derp.c", "dp.c",
        "fwd.c", "os.c", "h2.c", "netmap.c", "control.c", "tailnet.c",
    ] {
        files.push(tn.join("src").join(f));
    }
    files.push(mono.join("monocypher.c"));
    for f in [
        "init.c", "def.c", "inet_chksum.c", "ip.c", "mem.c", "memp.c", "netif.c", "pbuf.c", "tcp.c", "tcp_in.c", "tcp_out.c",
        "timeouts.c", "ipv4/ip4.c", "ipv4/ip4_addr.c",
    ] {
        files.push(lwip.join("src/core").join(f));
    }
    // All of BearSSL: the linker keeps only what the client uses.
    collect_c(&bearssl.join("src"), &mut files);
    b.files(&files);
    b.compile("tailnet");
    for d in ["src", "include", "lwip-port"] {
        println!("cargo:rerun-if-changed={}", tn.join(d).display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}

fn collect_c(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_c(&p, out);
        } else if p.extension().is_some_and(|e| e == "c") {
            out.push(p);
        }
    }
}
