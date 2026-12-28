#!/usr/bin/env python3
"""Teaches the few crates that touch the OS about the Switch. Run once after `cargo fetch`.

It edits cargo's unpacked sources in the build container (never a crate archive), and does
nothing the second time. Every edit is inside code for the `horizon` OS, so builds for other
systems from the same registry are unchanged. An edit whose text is not found stops the build."""
import glob, os, shutil, subprocess, sys

HOME = os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo"))
HERE = os.path.dirname(os.path.abspath(__file__))
VERSION = "13"

def crates(name):
    found = [d for d in glob.glob(f"{HOME}/registry/src/*/{name}-[0-9]*") if os.path.isdir(d)]
    if not found:
        raise SystemExit(f"patch_crates: {name} is not in the registry (cargo fetch first)")
    return found

def fresh(d):
    """An unpatched copy of the crate at `d`, or None when it is patched already."""
    mark = os.path.join(d, ".ps5nx")
    if os.path.exists(mark) and open(mark).read() == VERSION:
        return False
    crate = d.replace("/registry/src/", "/registry/cache/") + ".crate"
    shutil.rmtree(d)
    subprocess.run(["tar", "xzf", crate, "-C", os.path.dirname(d)], check=True)
    open(os.path.join(d, ".cargo-ok"), "w").write('{"v":1}')
    return True

def done(d):
    open(os.path.join(d, ".ps5nx"), "w").write(VERSION)
    # Cargo takes registry sources as unchanging: without this it would keep what it built from
    # the unpatched ones.
    built = os.environ.get("CARGO_TARGET_DIR")
    if built:
        shutil.rmtree(f"{built}/aarch64-nintendo-switch-homebrew", ignore_errors=True)
    print("patched", os.path.basename(d))

def edit(path, pairs):
    t = open(path).read()
    for old, new in pairs:
        if old not in t:
            raise SystemExit(f"patch_crates: {path}: {old!r} not found")
        t = t.replace(old, new)
    open(path, "w").write(t)

for d in crates("libc"):
    if "/libc-0.2." in d and fresh(d):
        tmp = d + ".tmp"
        subprocess.run([sys.executable, f"{HERE}/patch_libc.py", d, tmp], check=True)
        shutil.rmtree(d)
        os.rename(tmp, d)
        done(d)

ARM = 'all(target_os = "horizon", target_arch = "arm")'
# getrandom 0.4 takes a custom backend instead (core/src/sys.rs, .cargo/config.toml).
for d in crates("getrandom"):
    if "/getrandom-0.2" in d and fresh(d):
        for f in glob.glob(d + "/src/**/*.rs", recursive=True):
            if ARM in open(f).read():
                edit(f, [(ARM, 'target_os = "horizon"')])
        done(d)

for d in crates("ring"):
    if fresh(d):
        edit(d + "/build.rs", [('    "haiku",\n    "hurd",', '    "haiku",\n    "horizon",\n    "hurd",')])
        done(d)

for d in crates("mio"):
    if fresh(d):
        # mio's own waker for this OS is for one thread only: it cannot interrupt a poll that
        # another thread sits in. This one sends itself a datagram.
        shutil.copy(f"{HERE}/mio_waker.rs", d + "/src/sys/unix/waker/horizon.rs")
        edit(d + "/src/sys/unix/mod.rs", [
            ('#[cfg_attr(any(target_os = "horizon", all(target_os = "wasi", not(target_env = "p1"))), path = "waker/single_threaded.rs")]',
             # `--cfg ps5nx_loop` (test/run.sh) runs the Switch's event loop on Linux too.
             '#[cfg_attr(any(ps5nx_loop, target_os = "horizon"), path = "waker/horizon.rs")]\n'
             '    #[cfg_attr(all(target_os = "wasi", not(target_env = "p1")), path = "waker/single_threaded.rs")]'),
            ('    #[cfg_attr(all(\n        not(mio_unsupported_force_waker_pipe),\n        any(\n            target_os = "android",',
             '    #[cfg_attr(all(\n        not(ps5nx_loop),\n        not(mio_unsupported_force_waker_pipe),\n        any(\n            target_os = "android",')])
        edit(d + "/src/sys/unix/net.rs", [
            ('                    target_os = "qnx",\n                ))]\n                sin_len: 0,',
             '                    target_os = "qnx",\n                    target_os = "horizon",\n'
             '                ))]\n                sin_len: 0,')])
        for f in glob.glob(d + "/src/**/*.rs", recursive=True):
            t = open(f).read()
            n = t.replace('#[cfg(not(any(target_os = "horizon", target_os = "wasi")))]', '#[cfg(not(target_os = "wasi"))]') \
                 .replace('#[cfg(not(any(target_os = "wasi", target_os = "horizon")))]', '#[cfg(not(target_os = "wasi"))]') \
                 .replace('not(any(target_os = "wasi", target_os = "horizon"))', 'not(target_os = "wasi")') \
                 .replace('type PollFlagInt = libc::c_int;', 'type PollFlagInt = libc::c_short;')
            if n != t:
                open(f, "w").write(n)
        # Sockets are made non-blocking with a second call here (there is no SOCK_NONBLOCK).
        edit(d + "/src/sys/unix/net.rs", [
            ('        target_os = "espidf",\n        target_os = "haiku",\n        target_os = "vita",\n        target_os = "nto",',
             '        target_os = "espidf",\n        target_os = "horizon",\n        target_os = "haiku",\n        target_os = "vita",\n        target_os = "nto",'),
            ('            target_os = "espidf",\n            target_os = "vita",\n            target_os = "nto",',
             '            target_os = "espidf",\n            target_os = "horizon",\n            target_os = "vita",\n            target_os = "nto",')])
        # A registration that runs between two polls empties the waker, and with it a `Waker::wake`
        # sent at that moment. The token of that wake is still there: poll without waiting, and
        # report it.
        edit(d + "/src/sys/unix/selector/poll.rs", [
            ("if self.notify_waker.woken() {",
             "if self.notify_waker.woken() || self.pending_wake_token.lock().unwrap().is_some() {"),
            # Never a long wait inside the system's network service: a wake-up that got lost, or
            # could not be sent, costs a moment and not the whole network side. Coming back
            # early with nothing is an ordinary thing for a poll to do.
            ("            // Perform the poll.\n",
             "            #[cfg(any(ps5nx_loop, target_os = \"horizon\"))]\n"
             "            {\n"
             "                // The Switch's sleep ends every socket, the waker's too: poll on its\n"
             "                // replacement (waker/horizon.rs).\n"
             "                if let Some(fd) = self.notify_waker.mend(false) {\n"
             "                    fds.poll_fds[0].0.fd = fd;\n"
             "                }\n"
             "                let cap = Duration::from_millis(100);\n"
             "                timeout = Some(timeout.map_or(cap, |t| t.min(cap)));\n"
             "            }\n"
             "            // Perform the poll.\n"),
            # A poll the network service refuses (it does just after a sleep) is no reason to
            # end the loop, which is what its caller would do: a moment later it works again.
            ("            let num_events = poll(&mut fds.poll_fds, timeout)?;\n",
             "            #[cfg(not(any(ps5nx_loop, target_os = \"horizon\")))]\n"
             "            let num_events = poll(&mut fds.poll_fds, timeout)?;\n"
             "            #[cfg(any(ps5nx_loop, target_os = \"horizon\"))]\n"
             "            let num_events = match if crate::sys::unix::waker::refuse_now() {\n"
             "                Err(io::Error::from(io::ErrorKind::Other))\n"
             "            } else {\n"
             "                poll(&mut fds.poll_fds, timeout)\n"
             "            } {\n"
             "                Ok(n) => {\n"
             "                    crate::sys::unix::waker::IN_A_ROW.store(0, Ordering::Relaxed);\n"
             "                    n\n"
             "                }\n"
             "                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),\n"
             "                Err(_) => {\n"
             "                    use crate::sys::unix::waker::{IN_A_ROW, REFUSED};\n"
             "                    REFUSED.fetch_add(1, Ordering::Relaxed);\n"
             "                    std::thread::sleep(Duration::from_millis(20));\n"
             "                    // Ten in a row: it is the sockets (dead ones, after a sleep). Their\n"
             "                    // owners are told so and let go of them; the waker gets a new one.\n"
             "                    if IN_A_ROW.fetch_add(1, Ordering::Relaxed) >= 9 {\n"
             "                        IN_A_ROW.store(0, Ordering::Relaxed);\n"
             "                        if let Some(fd) = self.notify_waker.mend(true) {\n"
             "                            fds.poll_fds[0].0.fd = fd;\n"
             "                        }\n"
             "                        for (fd, data) in fds.fd_data.iter() {\n"
             "                            events.push(Event { token: data.token, events: libc::POLLERR | libc::POLLHUP });\n"
             "                            closed_raw_fds.push(*fd);\n"
             "                        }\n"
             "                        if let Some(token) = self.pending_wake_token.lock().unwrap().take() {\n"
             "                            events.push(Event { token, events: libc::POLLIN });\n"
             "                        }\n"
             "                        break;\n"
             "                    }\n"
             "                    0\n"
             "                }\n"
             "            };\n"),
            # The poll says the waker's socket is dead: a new one, and the wake still counts.
            ("            if notified {\n                self.notify_waker.ack_and_reset();",
             "            #[cfg(any(ps5nx_loop, target_os = \"horizon\"))]\n"
             "            let waker_events = if waker_events & (libc::POLLNVAL | libc::POLLERR | libc::POLLHUP) != 0 {\n"
             "                if let Some(fd) = self.notify_waker.mend(true) {\n"
             "                    fds.poll_fds[0].0.fd = fd;\n"
             "                }\n"
             "                libc::POLLIN\n"
             "            } else {\n"
             "                waker_events\n"
             "            };\n"
             "            if notified {\n                self.notify_waker.ack_and_reset();"),
            ("            if num_events == 0 {\n                return Ok(());",
             "            if num_events == 0 {\n"
             "                if let Some(token) = self.pending_wake_token.lock().unwrap().take() {\n"
             "                    events.push(Event { token, events: libc::POLLIN });\n"
             "                }\n"
             "                return Ok(());")])
        done(d)

for d in crates("tokio"):
    if fresh(d):
        # The "no peer credentials here" stub, for Unix sockets (which the app never opens).
        edit(d + "/src/net/unix/ucred.rs", [('target_os = "espidf",', 'target_os = "espidf",\n    target_os = "horizon",')])
        done(d)

# The AVA1 library, for the Switch's file rules: a file that is open can be neither renamed,
# replaced, nor opened again while someone writes it; folders cannot be opened to be synced; there
# are no advisory locks. These edits hold on every OS, so the Linux tests (tools/switchfs.c, which
# imposes the same rules) run the code the Switch runs.
for d in crates("ava1"):
    if fresh(d):
        s = d + "/src/"
        edit(s + "fslock.rs", [("    file.lock()?;", """    match file.lock() {
        // One process uses this folder, and its callers hold their own mutex.
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {}
        r => r?,
    }""")])
        edit(s + "journal.rs", [
            ("pub struct Journal {\n    f: File,", "pub struct Journal {\n    f: Option<File>,"),
            ("    #[cfg(unix)]\n    File::open(dir)?.sync_all()?;\n    #[cfg(not(unix))]\n    let _ = dir;", "    let _ = dir;"),
            ("        Ok(Self {\n            f,\n", "        Ok(Self {\n            f: Some(f),\n"),
            ("        let mut j = Self {\n            f,\n", "        let mut j = Self {\n            f: Some(f),\n"),
            ("        self.f.seek(io::SeekFrom::Start(self.len))?;", "        let len = self.len;\n        self.file()?.seek(io::SeekFrom::Start(len))?;"),
            ("    fn seek_end(&mut self)", """    fn file(&mut self) -> io::Result<&mut File> {
        self.f
            .as_mut()
            .ok_or_else(|| io::Error::other("the journal is closed: a rewrite of it failed"))
    }

    fn seek_end(&mut self)"""),
            ("        self.f.write_all(&fr)?;", "        self.file()?.write_all(&fr)?;"),
            ("        self.f.sync_all()?;", "        self.file()?.sync_all()?;"),
            ('        fs::rename(&tmp, self.dir.join("journal"))?;\n        sync_dir(&self.dir)?;\n        self.f = open_for_append(&self.dir.join("journal"))?;',
             '        self.f = None;\n        fs::rename(&tmp, self.dir.join("journal"))?;\n        sync_dir(&self.dir)?;\n        self.f = Some(open_for_append(&self.dir.join("journal"))?);'),
        ])
        edit(s + "packlog.rs", [("        #[cfg(unix)]\n        File::open(&self.dir)?.sync_all()?;\n", "")])
        edit(s + "verify.rs", [
            ("    path: PathBuf,\n    f: File,\n    shadow", "    path: PathBuf,\n    shadow"),
            ("            path: path.to_owned(),\n            f,\n", "            path: path.to_owned(),\n"),
            ("            std::fs::rename(tmp_path(&self.path), &self.path)?;\n            self.f = shadow;\n        } else {\n            self.f.sync_data()?;\n        }",
             "            drop(shadow);\n            std::fs::rename(tmp_path(&self.path), &self.path)?;\n        }"),
        ])
        edit(s + "recv.rs", [
            ("#[cfg(unix)] // a directory cannot be opened for sync on Windows\nfn sync_dirs", "#[cfg(any())]\nfn sync_dirs"),
            ("#[cfg(not(unix))]\nfn sync_dirs", "fn sync_dirs"),
            # Read through the descriptor that is writing the file, when there is one.
            ("""        let p = {
            let st = self.st.lock().unwrap();
            self.path(&st, id, true)
        };
        let f = open_nofollow(std::fs::OpenOptions::new().read(true), &p)?;
""", """        let (p, cached) = {
            let st = self.st.lock().unwrap();
            let cached = st.open.get(&id).map(|f| f.try_clone()).transpose()?;
            (self.path(&st, id, true), cached)
        };
        let f = match cached {
            Some(f) => f,
            None => open_nofollow(std::fs::OpenOptions::new().read(true), &p)?,
        };
"""),
            # A new large file gets its whole size at once: the Switch writes inside a file, not past
            # its end, and FAT32 needs to be told up front that a file will pass 4 GB.
            ("""        self.parents_for(&p)?;
        let open = || {
            open_nofollow(
                std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .read(true)""", """        self.parents_for(&p)?;
        let size = st.m.as_ref().and_then(|m| m.entry(id)).map_or(0, |e| e.size);
        let new = !p.exists();
        if let (true, Some(h)) = (new, NEW_FILE_HOOK.get()) {
            h(&p, size)?;
        }
        let open = || {
            open_nofollow(
                std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .read(true)"""),
            ("            r => r?,\n        };\n        st.open.insert(id, f.try_clone()?);",
             "            r => r?,\n        };\n        if new {\n            f.set_len(size)?;\n        }\n        st.open.insert(id, f.try_clone()?);"),
            ("/// Files under `root` on this computer:", """/// Runs before a `LocalSink` makes a large file: its path and final size.
pub static NEW_FILE_HOOK: std::sync::OnceLock<fn(&Path, u64) -> io::Result<()>> =
    std::sync::OnceLock::new();

/// Files under `root` on this computer:"""),
        ])
        done(d)
