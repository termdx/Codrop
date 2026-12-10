# OpenTUI notices

The release binaries of codrop are built with the `tui` feature, which statically links
[OpenTUI](https://opentui.com)'s native library (v0.9.17). That library bundles third-party code,
including a decode-only build of FFmpeg licensed under LGPL-2.1-or-later. These are the license
notices from OpenTUI's `opentui-native-v0.9.17-*.zip` release archives (identical across
platforms); `FFMPEG-SOURCE.md` says where to get the exact FFmpeg source and how to rebuild the
library with a modified FFmpeg.

Builds without the `tui` feature (e.g. `cargo install codrop`) link none of this.
