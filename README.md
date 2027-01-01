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
- **Saves**: every save on the PS5 in one list. Back one up to the SD card, and put a backup back;
  the save that is on the PS5 is backed up first, so a restore can be undone
- **Cheats**: the cheat engine of the PS5's helper, from the Switch: which games have cheat files,
  each cheat switched on or off while the game runs, and new cheat files fetched from the
  community's lists without a computer
- **Screenshots and clips**: what the PS5 captured, as thumbnails. Screenshots open over the whole
  screen, clips play straight from the PS5, and either can be copied to the SD card
- **Files**: browse the SD card and the PS5 side by side, then send, fetch, rename or delete
- **Transfers**: copy whole folders, with pause and cancel
- **Console**: free space on every drive, temperatures and fan speed
- **English or Spanish** (*inglés o español*): **Y** on the first screen chooses the language

## Screenshots

<img src="docs/screenshots/connecting.png" width="800" alt="The portal while the PS5 connects: a swirling blue ring with the console's name under it">

| Menu while playing | Files |
|---|---|
| ![The Remote Play menu over the picture: back to the game, PS button, Create button, statistics, stop](docs/screenshots/menu.png) | ![The Switch's SD card and the PS5's data folder side by side](docs/screenshots/files.png) |
| **Send, rename, delete** | **Transfers** |
| ![The actions for a folder: send to the PS5, rename, new folder, select all, refresh, delete](docs/screenshots/actions.png) | ![A folder being sent, with its progress](docs/screenshots/transfer.png) |
| **Storage and temperatures** | **Finding your PS5** |
| ![Free space on three drives, with temperatures and fan speed](docs/screenshots/console.png) | ![A PS5 found on the network, with its helper running](docs/screenshots/find.png) |
| **Saves** | **Backing up and restoring** |
| ![Six saves, each with its game, user, size and date](docs/screenshots/saves.png) | ![The choices for a save: back up to the SD card, restore a backup, delete a backup](docs/screenshots/save-options.png) |
| **Cheats** | **Screenshots and clips** |
| ![A running game's cheats, two of them switched on and applied](docs/screenshots/cheats.png) | ![Fifteen thumbnails of screenshots and clips, with the game and the date under each](docs/screenshots/captures.png) |
| **A screenshot** | **A clip playing** |
| ![A screenshot over the whole screen, with its game, date and size in a line at the bottom](docs/screenshots/screenshot.png) | ![A clip playing, with the time, a bar and the buttons at the bottom](docs/screenshots/clip.png) |

<sub>Taken from the app running on a computer, with a stand-in PS5 and made-up files, games and
saves. The coloured background stands where the game or a clip's picture would be, and test
patterns where screenshots would be. On a Switch the lettering looks slightly different.</sub>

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
| Saves: backup and restore | **Not tried yet** | A save backed up, changed and restored on a stand-in PS5, then compared byte for byte |
| Cheats | **Not tried yet** | Tested against a stand-in that answers as the helper's own code does; the real lists on GitHub were not asked by the tests |
| Screenshots | **Not tried yet** | Both kinds of file decoded from a real PS5's screenshots and looked at |
| Spanish | **Not tried yet** | Every tour of the screens run in Spanish too, and checked for text left in English |
| Clips | The list, and opening a clip from a real PS5: works. **Playing: not confirmed yet** | The reader's output decoded with FFmpeg from a real PS5's clips, picture for picture the same; the Switch's own decoding cannot be tried on a computer |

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

## Language

The app speaks English and Spanish. Press **Y** on the first screen (*Language / Idioma*) and
choose **English** or **Español**; the choice is kept on the SD card. Names that are not the
app's own stay as they are: files, games, your PS5 and its users.

*La app está en inglés y en español. Presiona **Y** en la primera pantalla (Language / Idioma) y
elige **Español**.*

A few technical details stay in English in either language: the statistics over the game, and the
reason in brackets that some error messages end with. A text missing from the Spanish table shows
in English. The table is [core/src/lang_es.txt](core/src/lang_es.txt): two lines for each text,
English then Spanish. Corrections are welcome.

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

## Saves

The **Saves** tab lists the save of every game and user on the PS5, newest first, with the game's
name where the PS5 has the game on its home screen. A game that is not there any more is listed
by its ID, as `CUSA00900`, unless the Captures tab found its name earlier.

- **X** backs up the save under the cursor: its folder is copied whole to
  `/switch/ps5upload/saves` on the SD card. Each backup is kept under its date and time.
- **A** opens the rest: **Restore a backup** and **Delete a backup**.
- A restore first backs up the save that is on the PS5 now (marked "before a restore"), then
  empties the save's folder and copies the backup into it. **Close the game on the PS5 first**: a
  running game writes over what is put there. The app refuses when it can see the game running.
- A backup goes back onto the PS5 and the user it was made from. The PS5 ties a save to both, so
  it is not a way to move saves to another console or account; ps5upload on a computer can.

A save can be large (some are over a gigabyte): the tab shows each one's size, and a backup is
refused when the SD card has no room for it. The copy shows under **Transfers** as well, where it
can be watched.

## Cheats

The **Cheats** tab is a remote control for the cheat engine in the PS5's helper, the same one
ps5upload uses. The helper keeps the cheat files in `/data/ps5upload/cheats` on the PS5 and writes
the switched-on cheats into the game while it runs.

- The list shows the games that have cheat files. **A** opens one, **A** on a cheat switches it.
  With the game running the change is made at once, and each cheat says what happened to it:
  applied, waiting for the game, or refused.
- **Y** turns the engine on and off. Off, switched-on cheats are kept but not applied when a game
  starts.
- **X** looks for cheat files by a game's name or ID in the community's lists on GitHub
  ([etaHEN/PS5_Cheats](https://github.com/etaHEN/PS5_Cheats) and
  [GoldHEN_Cheat_Repository](https://github.com/GoldHEN/GoldHEN_Cheat_Repository)), and **A** puts
  one on the PS5. Nothing is fetched until you search. A cheat file is made for one version of a
  game: the list shows which.
- **X** on an open game removes its cheat files again.

Cheats change a game's memory. A wrong one can crash the game or spoil a save: back the save up
first (the tab before this one). Use cheats offline only; in online play they can get an account
banned.

## Screenshots and clips

The **Captures** tab shows what the PS5 recorded, newest first, five to a row. **Y** shows only
screenshots, only clips, or all.

- **A** opens a screenshot over the whole screen. Left and right go to the one before and after,
  **Y** hides the line of text. The PS5 saves screenshots as JPEG or as JPEG XR; both are shown,
  and one taken in HDR is brought down to what the Switch's screen can show. A large JPEG XR
  screenshot takes a few seconds to open.
- **A** on a clip opens it, **A** again plays it from the PS5 without copying it first. While it
  plays: **A** pauses, left and right skip ten seconds, **L** and **R** a minute, **B** stops.
- **X** copies the file as it is to `/switch/ps5upload/captures` on the SD card.

Under each capture stands the name of its game. The app asks the PS5 for the names of the games
on its home screen. For a game that is not there any more, it reads the name out of one of that
game's screenshots: the PS5 writes the game's name into every screenshot it takes. The names found
are kept in `/switch/ps5upload/game-names.json` on the SD card, so each game is looked up once. A
game shows its ID, as `PPSA01234`, only when neither gives a name: a deleted game of which the PS5
has clips but no screenshot.

Clips the PS5 saved as MP4 play, and so do WebM clips with 8 bits a colour: the Switch's video
decoder reads those. **WebM clips in HDR (10 bits a colour) are not shown in the list**: the
Switch's video decoder cannot read them, and decoding them on its processor instead did not give
a right picture on a real Switch (version 0.7.1 tried). The line above the grid says how many are
left out. To have clips that play here, set the PS5 to record MP4 (Settings, Captures and
Broadcasts, Captures, Video Clip Format), or turn HDR off. A hidden clip is still on the PS5,
under `/user/av_contents/video`.

A copy on the SD card is the PS5's own file, a `.webm` or an `.mp4`. A computer or a phone plays
either; VLC and web browsers open WebM. Screenshots are shown at the Switch's 1280 x 720, also on
a TV.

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
| A capture shows an ID like `PPSA01234` and not the game's name | The game is no longer on the PS5 and none of its screenshots is left, so nothing on the PS5 says its name. Press **-** to look again after the list changed |
| A clip the PS5 has is not in the Captures tab | It is a WebM clip in HDR, which the Switch cannot play: see Screenshots and clips. Clips saved as MP4 are always shown |
| A clip stutters or its sound drops out | Its file comes over Wi-Fi while it plays: through Tailscale, or on weak Wi-Fi, copy it to the SD card with **X** instead |
| Saves, Cheats or Captures say the helper is too old | **Send the helper again** on the Console tab |
| Looking for cheats says GitHub could not be reached | The Switch needs the internet for that one step; the date and time of the Switch must be right |
| Remote Play drops now and then | The log says what both ends looked like: lines with `nothing from the console`, and the Wi-Fi signal of the Switch and of the PS5 |

The log is `/switch/ps5upload/log.txt` on the SD card (`log-previous.txt` is the run before). It
holds addresses and file names, but no keys, PINs or passcodes. The Remote Play keys are in
`remoteplay.json` beside it: do not share that file.

Not included: microphone, adaptive triggers, HDR, and the parts of ps5upload beyond what this page
lists: installing packages, automatic save backups, saves for another account or console, trophies,
mods, and its other tools.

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
runs the core's tests, `test/sim.sh` walks through the screens (a `.check` file beside a tour looks
at what it left on both sides afterwards), `test/colours.sh` checks the
picture's colours, `test/shader/run.sh` draws a test picture with the shaders' own text on the
computer, `test/nsp.sh` checks the NSP packer. With `PS5NX_LANG=es` a tour runs in Spanish and lists at its
end every text the Spanish table does not know. `test/gallery.sh` takes the screenshots on this page.
The pictures and clips in `test/captures` are test patterns made with FFmpeg.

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
- [jpeg-xr](https://github.com/jaxcksn/jpeg-xr) (MIT or Apache-2.0): the PS5's JPEG XR screenshots with 8 bits a colour
- [jxrlib](https://github.com/4creators/jxrlib) (BSD-2-Clause, [LICENSES/jxrlib-BSD-2-Clause.txt](LICENSES/jxrlib-BSD-2-Clause.txt)), Microsoft's JPEG XR decoder, in `third_party/jxrlib`: only the JPEG XR screenshots in HDR, which the other does not read. It is not safe against a damaged file, so nothing else is given to it
- [zune-jpeg](https://github.com/etemesi254/zune-image) (MIT, Apache-2.0 or Zlib): JPEG screenshots and thumbnails
- The cheat lists the app can search, [etaHEN/PS5_Cheats](https://github.com/etaHEN/PS5_Cheats) and [GoldHEN_Cheat_Repository](https://github.com/GoldHEN/GoldHEN_Cheat_Repository), are their makers' own and are not part of this app: it only fetches from them what you ask for
- AMD FidelityFX Super Resolution 1.0 (MIT, [LICENSES/FSR1-MIT.txt](LICENSES/FSR1-MIT.txt)): its edge-adaptive upsampling, rewritten in `shim/shaders/sharp.frag`
- [akira](https://github.com/chiaki-ng/akira), AGPL-3.0: in that shader, reading four texels at a time and leaving flat ground to plain stretching. `core/src/rp_stream/refs.rs` is after chiaki-ng's `bitstream.c` and `videoreceiver.c`
- FFmpeg with averne's nvtegra decoder (GPL), libopus (BSD), dav1d (BSD), zlib, deko3d (zlib), libnx (ISC), rustls (Apache-2.0, ISC or MIT), Mozilla's root certificates by way of webpki-roots (CDLA-Permissive-2.0)

Not made or approved by Sony, Nintendo or the ps5upload project.
