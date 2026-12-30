# jxrlib

Microsoft's JPEG XR reference codec (the "JPEG XR Porting Kit"), used to decode the HDR screenshots
a PS5 keeps as `.jxr`. BSD 2-Clause: see `LICENSE`.

- From: <https://github.com/4creators/jxrlib>
- Commit: `f7521879862b9085318e814c6157490dd9dbbdb4` (2017-06-15), the one Debian packages as
  jxrlib 1.2~git20170615.f752187.
- Changed: nothing. The files are as they are in that commit.

## What is here

| Folder | What |
|---|---|
| `common/include` | The headers the codec shares |
| `image/sys` | Its common part |
| `image/decode` | The decoder |
| `image/encode` | The encoder. The app never encodes: `jxrgluelib` names these functions, and the linker drops them (`--gc-sections`). The tests use it to write their pictures |
| `jxrgluelib` | The file format (the container) and the pixel formats |

## What was left out

`bin/` (Windows programs), `doc/`, `jxrencoderdecoder/` (the command-line programs), `jxrtestlib/`
(BMP, TIFF, PNM and other files for those programs), `image/x86/` (a header for Windows only),
`image/decode/strdec_x86.c` and `image/encode/strenc_x86.c` (SSE2, for Windows), the Visual Studio
projects, `Makefile` and `libjxr.pc.in`.

## How it is built

By `build.rs` with the `cc` crate, for the Switch and for Linux alike, with `-D__ANSI__
-DDISABLE_PERF_MEASUREMENT -DNDEBUG`, warnings off, and the two functions of `jxr_glue.c` over it.

## It trusts its input

jxrlib does not check the picture's data as it decodes: one wrong byte in it is likely to make it
read or write outside its tables, or never finish. With the address sanitizer, 118 of 150 copies of
a real capture with one to three bytes changed went wrong, most of them at
`DecodeSignificantRun` (`image/decode/segdec.c:360`). ps5upload decodes in a process of its own for
this reason. The Switch has no such thing, so the app gives jxrlib only what nothing else reads
(HDR pictures), and only after checking the container itself (`jxr_head` in `pic.rs`): a file that
is cut short never reaches it.
