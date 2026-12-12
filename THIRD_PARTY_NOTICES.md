# Third-party notices

## FFmpeg

The Windows release of Muse Film Studio embeds an FFmpeg executable, built by
[BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds) (the `win64-lgpl` variant).
FFmpeg is licensed under the GNU Lesser General Public License (LGPL) version 2.1 or later.

- FFmpeg: https://ffmpeg.org
- License: https://ffmpeg.org/legal.html
- Source code of the build: https://github.com/BtbN/FFmpeg-Builds and https://git.ffmpeg.org/ffmpeg.git

On first use the executable is written to `data/bin/ffmpeg.exe` next to `MuseFilmStudio.exe`
and run as a separate program. You can replace that file with any other FFmpeg build.

## Rust crates

Muse Film Studio is built with open-source Rust crates (axum, tokio, tower, tower-http, serde_json,
ureq, regex, chrono, deunicode, open, md5) under the MIT and/or Apache-2.0 licenses.

## useapi.net / Meta Muse

Muse Film Studio calls the third-party useapi.net Muse API, which is not affiliated with Meta.
Use of Muse is subject to Meta's terms; use of useapi.net is subject to its terms.
