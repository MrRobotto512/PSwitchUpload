<div align="center">

<img src="icon.jpg" width="110" alt="">

# PSwitchUpload

**Play your PS5 on your Switch, and move files between them.**<br>
A homebrew app for Atmosphère and jailbroken PS5s, based on [ps5upload](https://github.com/phantomptr/ps5upload).

**[Download](https://github.com/MrRobotto512/PSwitchUpload/releases/latest)** ·
[Install](#install) · [First time](#first-time) · [Controls](#controls-while-playing) · [Problems](#if-something-is-wrong)

<img src="docs/screenshots/play.png" width="800" alt="The Play tab: a large Start Remote Play button above the picture, quality and controller settings">

</div>

## What it does

- **Remote Play**: 720p or 1080p, up to 60 frames per second, with sound, vibration, motion and the touchscreen as touchpad
- **Docked and handheld settings**: 1080p for the TV, 720p in your hands, or whatever you set
  for each. The app changes over by itself, and offers a quick reconnect when you dock during a game
- **Wakes the PS5** from rest mode, when its power settings allow it
- **A portal** that swirls while the PS5 connects, then opens onto the game
- **Files**: browse the SD card and the PS5 side by side, then send, fetch, rename or delete
- **Transfers**: copy whole folders, with pause and cancel
- **Console**: free space on every drive, temperatures and fan speed

## Screenshots

<img src="docs/screenshots/connecting.png" width="800" alt="The portal while the PS5 connects: a swirling blue ring with the console's name under it">

| Menu while playing | Files |
|---|---|
| ![The Remote Play menu over the picture: back to the game, PS button, Create button, statistics, stop](docs/screenshots/menu.png) | ![The Switch's SD card and the PS5's data folder side by side](docs/screenshots/files.png) |
| **Send, rename, delete** | **Transfers** |
| ![The actions for a folder: send to the PS5, rename, new folder, select all, refresh, delete](docs/screenshots/actions.png) | ![A folder being sent, with its progress](docs/screenshots/transfer.png) |
| **Storage and temperatures** | **Finding your PS5** |
| ![Free space on three drives, with temperatures and fan speed](docs/screenshots/console.png) | ![A PS5 found on the network, with its helper running](docs/screenshots/find.png) |

<sub>Taken from the app running on a computer, with a stand-in PS5 and made-up files. The coloured
background stands where the game would be. On a Switch the lettering looks slightly different.</sub>

## What has been tested

| | On a real Switch | On a computer |
|---|---|---|
| Remote Play | Works on one Switch and PS5 | Tested |
| HOME Menu icon (NSP) | Works on the same Switch | Contents checked |
| Updating from the app | Works on the same Switch, as NRO and as NSP | Download and checks tested; installing cannot be |
| File transfers | **Not tried yet** | Tested |

Try transfers with a small file you have a copy of first. If something works or fails for you, please
[open an issue](https://github.com/MrRobotto512/PSwitchUpload/issues) with your Switch firmware and
Atmosphère versions.

## Install

You need a Switch with Atmosphère, and a jailbroken PS5. Take one of these from
[Releases](https://github.com/MrRobotto512/PSwitchUpload/releases/latest):

- **PS5Upload.nsp**: an icon on the HOME Menu. Install it with DBI or another installer. The Switch
  needs up-to-date signature patches.
- **ps5upload.nro**: copy it to `/switch/` on the SD card. Start it in title mode: hold **R** while
  opening any installed game, then choose PS5Upload. From the Album it gets much less memory, and
  Remote Play may not start.

### Updating

Choose **Check for updates** on the first screen. It downloads the newest release from this page,
checks it, and installs it: the NSP in place on the HOME Menu, the NRO over its own file. The app
contacts GitHub only when you choose this.

Versions before 0.2.0 cannot do it, so update those by hand once. For the NSP, delete the old version
from the HOME Menu first, then install the new one. Keep `/switch/ps5upload` on the SD card: it holds
your pairing and settings.

## First time

1. Turn the PS5 on and jailbreak it as usual, with an ELF loader running (port 9021). Both consoles
   must be on the same network. A PS5 user with an activated account must be signed in; ps5upload's
   offline account activation counts, but this app cannot do it.
2. Choose **Find a PS5 on the network**, or enter its address.
3. If the helper is not running, choose **Send the helper**.
4. On the **Play** tab, choose **Start Remote Play**. The first start pairs the Switch, and asks
   before it switches Remote Play on in the PS5's settings.

| Entering the PS5's code, when it asks for one | Turning on Remote Play |
|---|---|
| ![The app asks for the six-digit code the PS5 shows](docs/screenshots/pair.png) | ![The app asks before it turns on Remote Play](docs/screenshots/turn-on.png) |

After that the helper is not needed for playing: choose the PS5 on the first screen, then **Remote
Play**. A PS5 in rest mode is woken, if its Power Saving settings allow staying connected to the
internet and being turned on from the network.

With more than one PS5, give each a name of your own: **X** on a saved PS5, then **Rename**.

## Controls while playing

| Switch | PS5 |
|---|---|
| B, A, Y, X | Cross, Circle, Square, Triangle (or by name: see the settings) |
| L, R, ZL, ZR | L1, R1, L2, R2 (fully pressed or not at all) |
| Stick clicks | L3, R3 |
| + | Options |
| − | Touchpad click |
| Touchscreen | Touchpad; a short tap clicks it there |
| − and + together | Menu: PS button, Create button, statistics, stop. There, too, B is Cross: B chooses, A goes back |

## If something is wrong

| Problem | Try |
|---|---|
| Black or broken picture | **Compatible picture** on the Play tab |
| Stutter | A lower **Quality**, 30 frames per second, 5 GHz Wi-Fi, or a wired PS5 |
| "Still finishing the last session" | Nothing: it tries again by itself |
| Remote Play is off on the PS5 | **Remote Play** on the Play tab shows it and turns it on. "Not for this user" means the PS5 reports no permission for the signed-in user |
| The PS5 refuses the Switch | **Pair again** on the Play tab |
| A search takes too long | **B** stops it |
| The app stopped answering | Lines that begin with `stall:` in the log say what it was waiting for |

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
picture's colours, `test/nsp.sh` the NSP packer. `test/gallery.sh` takes the screenshots on this page.

## Licence

AGPL-3.0-only as a whole ([LICENSE](LICENSE)), because Remote Play comes from chiaki-ng by way of ps5upload. Whoever
passes the app on must also offer this source. From ps5upload,
some with small changes noted at the top: in `core/src`, `app_gen.rs`, `ddp.rs`, `remoteplay.rs`,
`rp_*.rs` and `rp_stream/`.

- [ps5upload](https://github.com/phantomptr/ps5upload), GPL-3.0: the protocol, the helper, the Remote Play code
- [chiaki-ng](https://github.com/streetpea/chiaki-ng), AGPL-3.0: Remote Play
- [playactor](https://github.com/dhleong/playactor), ISC: Remote Play registration
- FFmpeg with averne's nvtegra decoder (GPL), libopus (BSD), dav1d (BSD), zlib, deko3d (zlib), libnx (ISC), rustls (Apache-2.0, ISC or MIT), Mozilla's root certificates by way of webpki-roots (CDLA-Permissive-2.0)

Not made or approved by Sony, Nintendo or the ps5upload project.
