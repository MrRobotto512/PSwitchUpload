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

- **Remote Play**: 360p to 1080p, up to 60 frames per second, with sound, vibration, motion and the touchscreen as touchpad
- **Docked, handheld and away settings**: 1080p for the TV, 720p in your hands, a lighter 540p
  through Tailscale, or whatever you set for each. The app changes over by itself, and offers a
  quick reconnect when you dock during a game
- **A sharper small picture**: a picture smaller than the screen is enlarged along its edges, with
  the upsampling of AMD's FidelityFX Super Resolution 1.0, instead of being stretched; its edges
  can be sharpened further in two steps
- **No smeared pictures**: when data is lost on the way, the PS5 is told which pictures are gone
  and repairs with a small picture built on an older one, as chiaki-ng has it do. The last clean
  picture stays for that moment instead of the broken ones in between
- **Wakes the PS5** from rest mode, when its power settings allow it
- **Shows which PS5 is on**: each saved PS5 says on the first screen whether it is on, in rest mode,
  or reached through Tailscale
- **Away from home**: Tailscale is built in, so the Switch reaches your PS5 from anywhere through your
  own Tailscale network, with no ports opened on your router and no PSN
- **A second player**: the Switch joins a game on the PS5 as Player 2, with the PS5's picture or as a
  controller only, while someone else plays as Player 1 at the PS5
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
| A second player | **Not tried yet** | Tested against ps5upload's own controller code |
| The sharper small picture | **Not tried yet** | The shader's own text drawn on a computer |
| Repairs after lost data | **Not tried yet** | Tested against a stand-in PS5 that repairs as chiaki-ng's code expects of a real one |
| A direct link through Tailscale from a network with other Tailscale devices | **Not tried yet** | Its code's tests pass; no such network to try on |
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

## A second player

Someone plays at the PS5 with a controller, as Player 1, and the Switch joins the same game as
Player 2. The PS5's helper makes a second controller on the console (the same way ps5upload's Play
Rooms do), and the Switch's buttons, sticks, touchscreen and motion go to it. The helper has to be
running, and the Switch must have connected to it once.

- On the first screen choose the PS5, then **Join as Player 2**. On the **Play** tab it is **X**.
- **With the picture on this Switch** starts Remote Play for picture and sound; its own controller,
  which is Player 1's, is left alone. **Controller only** shows no picture: you look at the TV.
- The PS5 asks who is using a new controller once its PS button is pressed. The app offers to press
  it; then pick a user on the picture or the TV.
- During Remote Play the menu (− and + together) changes over at any time: **Join as Player 2**, and
  **Play as Player 1 again**.
- If Player 2 is taken, the Switch becomes Player 3 or 4.

A PS5 gives one Remote Play picture at a time: while another device is on Remote Play, the Switch
can only join as a controller. ps5upload's notes report the PS5's second controllers working on
system software 13.60 and some older versions; on others the PS5 may refuse the controller or its
buttons, and the app then says so.

Joining a Play Room that ps5upload hosts on a computer is not built yet.

## Away from home

Sony's own way to play from anywhere goes through PSN. This one goes through
[Tailscale](https://tailscale.com), a private network between your own devices; a free account is
enough. The Switch and the PS5 each join it as a device of their own. Set both up at home:

1. On the first screen choose **Tailscale: play away from home**, then **Sign in to Tailscale**. The
   Switch shows a link as a picture: scan it with your phone and sign in to your Tailscale account
   there. Nothing is typed on the Switch.
2. Connect to the PS5, open the **Console** tab and choose **Tailscale**, then **Put this PS5 on
   Tailscale**, and sign in the same way. The helper on the PS5 must be 12.0.0 or newer.
3. Choose **Try it now, from home** in the same place to see it work before you leave: the app then
   reaches the PS5 through Tailscale although it is next to you. **Back to the home network** ends it.

Away from home nothing changes in how you use the app: choose the PS5, then **Remote Play**. The home
address is always tried first; when it is silent, the app goes through Tailscale by itself and the
log says so.

- **Keep the PS5 switched on.** In rest mode it leaves Tailscale, and it can only be woken at home.
- A Switch that was away when the PS5 joined finds it by itself: it asks the devices of your network
  that may be a PS5, and takes one only when it answers with the key it was paired with. **Look for
  my PS5s** under Tailscale does it again; **X** on a saved PS5, then **Tailscale address**, takes a
  typed one. The PS5 must have this Switch on its list: PS5Upload on a computer at home can add it.
- The PS5 serves only Remote Play and PS5Upload through Tailscale, and only to the devices on its
  own list; the Switch puts itself on that list while it is at home.
- Through Tailscale the PS5 is asked for the **Away from home** settings on the Play tab (choose them
  with **Settings for**): 540p at 4 Mbps in H.265 until you change them. A picture that arrives
  whole looks better than a larger one with holes in it.
- "Direct" is as fast as your home connection's upload allows. "Relayed" goes through Tailscale's
  servers, is slower and loses data: lower the picture and the quality further. The statistics
  and the log say which it is. A start waits up to three seconds for a direct link.
- The Switch takes a Tailscale port of its own at each start, not the usual 41641: where another
  device of your Tailscale network sits behind the same router (a PC at work), two devices on
  that one port cannot both get a direct link to the PS5. When a link stays relayed while you
  play, the app tries another port by itself, twice at most; the log says so in lines that begin
  with `tailscale: disco:`.
- Sending the helper works only at home.
- A sign-in runs out after some months unless you turn off key expiry for the device on Tailscale's
  admin page (Machines).

## If something is wrong

| Problem | Try |
|---|---|
| Black or broken picture | **Compatible picture** on the Play tab |
| A picture that looks wrong only when it is smaller than the screen | Set **Sharper picture** on the Play tab to Off. "Sharpened" and "sharpened more" make edges harder still; plain On is the mildest |
| Stutter | A lower **Quality**, a smaller **Picture**, 30 frames per second, 5 GHz Wi-Fi, or a wired PS5 |
| The picture stands still for a moment now and then | Data was lost on the way and the app waited for the PS5's repair: a lower **Quality** loses less. The log counts both kinds in lines with `losses so far`: those the PS5 repaired with a small picture, and those a whole one had to be asked for. **Hide broken pictures** off shows the smeared pictures in between instead |
| "Still finishing the last session" | Nothing: it tries again by itself |
| Remote Play is off on the PS5 | **Remote Play** on the Play tab shows it and turns it on. "Not for this user" means the PS5 reports no permission for the signed-in user |
| The PS5 refuses the Switch | **Pair again** on the Play tab |
| A search takes too long | **B** stops it |
| The app stopped answering | Lines that begin with `stall:` in the log say what it was waiting for |
| Remote Play ended after the Switch slept | Sleep ends every connection: start Remote Play again |
| Away from home the PS5 is not found | It must be switched on, not in rest mode, with its helper running. At home, look at **Console**, **Tailscale**: both devices must say they are on your network |
| Tailscale connects, but the PS5 is only reached "relayed" or not at all | The date and time of the Switch must be right: Tailscale's relay servers are checked against them |
| Tailscale stays on "Connecting" | The network the Switch is on must let it reach the internet; some guest networks need a sign-in page first, which the Switch cannot show |
| Remote Play drops now and then | The log says what both ends looked like: lines with `nothing from the console`, and the Wi-Fi signal of the Switch and of the PS5 |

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
picture's colours, `test/shader/run.sh` draws a test picture with the shaders' own text on the
computer, `test/nsp.sh` checks the NSP packer. `test/gallery.sh` takes the screenshots on this page.

## Licence

AGPL-3.0-only as a whole ([LICENSE](LICENSE)), because Remote Play comes from chiaki-ng by way of ps5upload. Whoever
passes the app on must also offer this source. From ps5upload,
some with small changes noted at the top: in `core/src`, `app_gen.rs`, `ddp.rs`, `remoteplay.rs`,
`rp_*.rs`, `rp_stream/` and `tailnet.rs`.

- [ps5upload](https://github.com/phantomptr/ps5upload), GPL-3.0: the protocol, the helper, the Remote Play code
- [chiaki-ng](https://github.com/streetpea/chiaki-ng), AGPL-3.0: Remote Play
- [playactor](https://github.com/dhleong/playactor), ISC: Remote Play registration
- ps5upload's tailnet core in `tailnet/` (GPL-3.0-or-later), which ports protocol code of [Tailscale](https://github.com/tailscale/tailscale) (BSD-3-Clause) and wireguard-go (MIT) to C: see [tailnet/NOTICE](tailnet/NOTICE). With it, in `third_party/`: [lwIP](https://savannah.nongnu.org/projects/lwip/) (BSD-3-Clause), [BearSSL](https://www.bearssl.org/) (MIT), [Monocypher](https://monocypher.org) (CC0-1.0 or BSD-2-Clause)
- [qrcodegen](https://www.nayuki.io/page/qr-code-generator-library) (MIT): the sign-in link as a picture
- AMD FidelityFX Super Resolution 1.0 (MIT, [LICENSES/FSR1-MIT.txt](LICENSES/FSR1-MIT.txt)): its edge-adaptive upsampling, rewritten in `shim/shaders/sharp.frag`
- [akira](https://github.com/chiaki-ng/akira), AGPL-3.0: in that shader, reading four texels at a time and leaving flat ground to plain stretching. `core/src/rp_stream/refs.rs` is after chiaki-ng's `bitstream.c` and `videoreceiver.c`
- FFmpeg with averne's nvtegra decoder (GPL), libopus (BSD), dav1d (BSD), zlib, deko3d (zlib), libnx (ISC), rustls (Apache-2.0, ISC or MIT), Mozilla's root certificates by way of webpki-roots (CDLA-Permissive-2.0)

Not made or approved by Sony, Nintendo or the ps5upload project.
