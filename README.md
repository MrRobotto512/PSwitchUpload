# PSwitchUpload: PS5Upload for the Nintendo Switch

Remote Play and file management for a jailbroken PS5, as a homebrew app for Atmosphère. It is based
on [ps5upload](https://github.com/phantomptr/ps5upload) 14.0.11 and uses the same helper on the PS5.

Remote Play from the NRO is confirmed working on one real Switch and PS5 (December 2026), by its
user's report. Which picture settings were used is not recorded. The NSP installs and opens on the same
Switch. File transfers have only been tested on a computer so far.

## Install

You need a Switch with Atmosphère, and a jailbroken PS5. Take one of these from
[Releases](https://github.com/MrRobotto512/PSwitchUpload/releases):

- **PS5Upload.nsp**: an icon on the HOME Menu. Install it with DBI or another installer. The Switch
  needs up-to-date signature patches.
- **ps5upload.nro**: copy it to `/switch/` on the SD card. Start it in title mode: hold **R** while
  opening any installed game, then choose PS5Upload. From the Album it gets much less memory, and
  Remote Play may not start.

## First time

1. Turn the PS5 on and jailbreak it as usual, with an ELF loader running (port 9021). Both consoles
   must be on the same network. A PS5 user with an activated account must be signed in; ps5upload's
   offline account activation counts, but this app cannot do it.
2. Choose **Find a PS5 on the network**, or enter its address.
3. If the helper is not running, choose **Send the helper**.
4. On the **Play** tab, choose **Start Remote Play**. The first start pairs the Switch, and asks
   before it switches Remote Play on in the PS5's settings.

After that the helper is not needed for playing: choose the PS5 on the first screen, then **Remote
Play**. A PS5 in rest mode is woken, if its Power Saving settings allow staying connected to the
internet and being turned on from the network.

## Controls while playing

| Switch | PS5 |
|---|---|
| B, A, Y, X | Cross, Circle, Square, Triangle (or by name: see the settings) |
| L, R, ZL, ZR | L1, R1, L2, R2 (fully pressed or not at all) |
| Stick clicks | L3, R3 |
| + | Options |
| − | Touchpad click |
| Touchscreen | Touchpad; a short tap clicks it there |
| − and + together | Menu: PS button, Create button, statistics, stop |

## If something is wrong

| Problem | Try |
|---|---|
| Black or broken picture | **Compatible picture** on the Play tab |
| Stutter | A lower **Quality**, 30 frames per second, 5 GHz Wi-Fi, or a wired PS5 |
| "Still finishing the last session" | Nothing: it tries again by itself |
| The PS5 refuses the Switch | **Pair again** on the Play tab |

The log is `/switch/ps5upload/log.txt` on the SD card (`log-previous.txt` is the run before). It
holds addresses and file names, but no keys, PINs or passcodes. The Remote Play keys are in
`remoteplay.json` beside it: do not share that file.

Not included: microphone, adaptive triggers, HDR, playing away from home, and the parts of ps5upload
beyond files, transfers, storage and temperatures.

## Building

Everything builds in a Docker container (`docker/Dockerfile`: devkitPro's Switch SDK and nightly
Rust, both pinned). The helper is ps5upload's own, unchanged, and is not kept in this repository:

    mkdir -p romfs
    curl -fL -o romfs/ps5upload.elf https://github.com/phantomptr/ps5upload/releases/download/v14.0.11/ps5upload-14.0.11.elf
    echo "f063c1cc27828f96709243bce369d3c1544353b52f1ad978627dd5fe48f42faa  romfs/ps5upload.elf" | sha256sum -c
    docker build -t pswitchupload docker
    docker run --rm -v "$PWD:/work/app" -v pswitchupload-target:/target pswitchupload /work/app/tools/build_nro.sh

That makes `dist/ps5upload.nro` and the parts of the NSP. To pack `PS5Upload.nsp`, with Python 3.8
or newer:

    python dist/nsp/make_nsp.py path/to/prod.keys

It needs two keys from a `prod.keys` file, which are the same on every Switch. It runs only on your
computer, never sends or prints the keys, and does not put them in the NSP. Never share `prod.keys`
or commit it.

### Tests

The tests need ps5upload's source in a folder named `ps5upload` beside this one, and both folders
mounted in the container. `test/build_fakeps5.sh` builds a stand-in PS5 from it; then `test/run.sh`
runs the core's tests, `test/sim.sh` walks through the screens, `test/colours.sh` checks the
picture's colours and `test/nsp.sh` the NSP packer.

## Licence

AGPL-3.0-only as a whole ([LICENSE](LICENSE)), because Remote Play comes from chiaki-ng by way of ps5upload. Whoever
passes the app on must also offer this source. From ps5upload,
some with small changes noted at the top: in `core/src`, `app_gen.rs`, `ddp.rs`, `remoteplay.rs`,
`rp_*.rs` and `rp_stream/`.

- [ps5upload](https://github.com/phantomptr/ps5upload), GPL-3.0: the protocol, the helper, the Remote Play code
- [chiaki-ng](https://github.com/streetpea/chiaki-ng), AGPL-3.0: Remote Play
- [playactor](https://github.com/dhleong/playactor), ISC: Remote Play registration
- FFmpeg with averne's nvtegra decoder (GPL), libopus (BSD), dav1d (BSD), zlib, deko3d (zlib), libnx (ISC)

Not made or approved by Sony, Nintendo or the ps5upload project.
