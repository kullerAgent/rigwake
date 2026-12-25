# Other people's work

RigWake's own code is under the MIT licence, see [LICENSE](LICENSE). This page lists what is not
ours.

This repo holds source only. Two fonts are the only files of others in it. The rest is fetched
by the build tools on your PC when you build.

| Thing | Where | Licence | In this repo? |
|---|---|---|---|
| Doto, Martian Mono (fonts) | `wake/app/fonts` | SIL Open Font License 1.1 | Yes. The licence texts lie beside them |
| 80 Rust libraries | built into the screen helper | MIT, Apache-2.0, BSD, Zlib or Unlicense. One adds Unicode-3.0 | No. The list: [docs/wake/screen-libraries.md](docs/wake/screen-libraries.md) |
| Rust's own library, MinGW's start files | built into the screen helper | MIT or Apache-2.0. Public domain and permissive | No |
| QRCoder, System.IO.Ports | built into RigWake Setup | MIT | No |
| .NET 10, xunit | to build and test Setup | MIT, Apache-2.0 | No |
| ESP32 Arduino core 3.3.12 | built into the firmware | LGPL-2.1, with Apache-2.0, BSD and MIT parts (ESP-IDF, mbedTLS, lwIP, FreeRTOS) | No |
| NVIDIA's header `nvEncodeAPI.h` | `wake/screen/src/video/nvenc_layout.rs` holds sizes and numbers read from it | MIT. Its notice is below | The header: no. The numbers: yes |
| ntfy.sh, Vercel | services the app uses | their own terms of use | No code of theirs |

Nothing else is from others: the app, the tests and the tools use only what the browser and
Node bring. The icons are our own. No video codec code is in RigWake: the graphics card encodes
and the phone decodes.

## If you hand out built programs

This repo hands out none. If you do, the duties are yours:

- A built helper or Setup must carry the notices of the libraries built into it.
- A built firmware file must come with its source and the notices of the ESP32 core's parts.
- The fonts keep their licence texts beside them, as they are here.

## The NVIDIA header

`nvenc_layout.rs` is made by `wake\tools\screen.ps1 layout` from NVIDIA's public header, as
kept in FFmpeg's `nv-codec-headers` at the tag `n13.0.19.1`. You need the header only to make
that file again.

The header's own first lines put it, and it alone, under the MIT licence. The terms are those in
[LICENSE](LICENSE), with this notice:

> Copyright (c) 2010-2024 NVIDIA Corporation
