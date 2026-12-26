# Emby Theater for Linux (Tauri)

A native Linux client for the [Emby](https://emby.media) Theater TV web app,
built on Tauri + WebKitGTK. The Electron Emby Theater ended at 3.0.21; this
continues that lineage as a ground-up rewrite. It loads the same
[tv.emby.media](http://tv.emby.media) client the official apps do, in a native
shell with Linux integrations — no bundled Chromium, a 2.7 MB `.deb`, and a
fraction of the memory footprint.

## Features

- **The real Theater client** — the TV web app in a native window, with both
  TV (fullscreen, remote-driven) and desktop layouts
- **Hardware-accelerated playback** through GStreamer — VA-API on x86 desktops,
  vc4 on Raspberry Pi — with per-device profiles derived on real hardware
- **HDMI-CEC** — drive playback with the TV remote: navigation, volume, power
- **Wake-on-LAN** and automatic server discovery (UDP 7359) on the login screen
- **Correct server identity** — shows in your server's device list as "Emby
  Theater" with your hostname and the Emby icon, not the browser user-agent the
  web client would report; the back menu can also shut down or restart the host
- **Forward seeks that work** on direct-play streams — reading `seekable` before
  the container index loads makes WebKitGTK/GStreamer clamp every seek to the
  download buffer, which broke fast-forward and chapter jumps

## Download

Grab packages for the current release from the
[releases page](https://github.com/hatharry/emby-theater-tauri/releases):

| Platform | Packages |
|---|---|
| x86_64 | `.deb`, `.rpm`, `.AppImage` |
| arm64 (Pi 4/5 64-bit, other aarch64) | `.deb` |
| armhf (32-bit Raspberry Pi OS) | `.deb` |

```sh
# Debian / Ubuntu / Raspberry Pi OS
sudo apt install ./emby-theater_4.*.deb
```

```sh
# Fedora / RHEL — get an unencumbered FFmpeg first (see "Codecs on Fedora and
# RHEL"), then install:
sudo dnf install https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm
sudo dnf swap ffmpeg-free ffmpeg --allowerasing
sudo dnf install ./emby-theater-4.*.rpm
```

```sh
# Anywhere else — the AppImage needs nothing from the distro
chmod a+x emby-theater_4.*.AppImage
./emby-theater_4.*.AppImage
```

### Codecs on Fedora and RHEL

Those distros satisfy the GStreamer codec dependency with `ffmpeg-free`, a
patent-restricted build with no software decoders for E-AC-3 or HEVC — and on
Fedora 45 not even H.264, since their VA-API plugins compile hardware decode out
too (the legacy `gstreamer1-vaapi` package is obsoleted and was built with the
same codec table). RPM Fusion's `ffmpeg` registers `avdec_h264`, `avdec_eac3`
and `avdec_h265`, which is what the swap above buys you; no extra VA-API codec
plugin is needed after it. On RHEL/Alma, enable EPEL and CRB first.

Debian and Ubuntu ship the full codec set, so the `.deb` needs none of this. The
AppImage needs none either: it bundles its own WebKitGTK, GStreamer, the
VA-API/HEVC plugins modern distros leave out, and a full-patent FFmpeg — and at
startup `LD_PRELOAD`s the host's Wayland EGL/client and `libva` libraries so
Mesa and the distro's GPU drivers keep working alongside the bundle.

## Requirements

- WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`)
- GStreamer plugins for playback — `base`, `good`, `bad`, `libav`, `gl` (the
  OpenGL video sinks) and `vaapi` for hardware decode. Declared as
  `gstreamer1.0-*` in the `.deb` and `gstreamer1-plugins-*` / `gstreamer1-libav`
  in the `.rpm`; the AppImage carries its own set
- `cec-utils` (`libcec` on Fedora/RHEL) for HDMI-CEC, pulled in by the packages

## Configuration

Optional environment variables, set in the environment you launch from:

| Variable | Effect |
|---|---|
| `EMBY_THEATER_NO_TEXTFIX=1` | Disable the bundled `webkittextfix` subtitle tracer (below) |
| `EMBY_THEATER_FORCE_X11=1` | Keep the AppImage's forced X11 backend in a Wayland session, instead of switching to native Wayland |

Other runtime workarounds are applied for you: WebKit's DMA-BUF/SHM flags on
NVIDIA hosts, the AppImage's `LD_PRELOAD`, and the `v4l2slh265dec` rank change on
Raspberry Pi. [platform.rs](src/code/platform.rs) and [lib.rs](src/code/lib.rs)
document why each exists.

**`webkittextfix`**: a direct-play file whose embedded text subtitle has its
first cue beyond the demuxer's read-ahead (signs-only tracks, long cold opens)
used to spin forever, because WebKitGTK links its WebVTT encoder only when the
first subtitle *buffer* arrives and the text sink never prerolls. The bundled
GStreamer tracer ([webkittextfix.c](src/gst/webkittextfix.c)) does that link at
CAPS time instead.

## TV layout and HDMI-CEC

Setting the client's *View mode* to **TV** goes fullscreen and hides the cursor,
since a remote drives that layout; the choice persists across launches.
**Settings → Playback → HDMI-CEC** then has a switch and two pickers: **Enable
HDMI-CEC** turns this app's CEC support on or off, and while it is on, **HDMI
port** (the TV input this machine is wired to, so the remote's buttons arrive)
and **CEC adapter** (for boards with one adapter per port, e.g. Raspberry Pi 4)
— both auto-detecting by default.

Switch HDMI-CEC off if something else on the machine already drives the adapter,
such as a CEC remote-key mapper: the app stops running its own `cec-client`, so
the TV remote's buttons go to that program instead. The adapter is released as
soon as the setting is saved, and the choice persists across launches (it is
read at startup, before the CEC reader starts).

## Raspberry Pi

Tested on a Pi 4 under Raspberry Pi OS (bookworm and trixie, labwc and GNOME).
Its playback profile came from playing a full container-by-codec matrix on real
hardware: H.264 direct-plays through vc4, as do VP8/VP9/MPEG-4, but HEVC, AV1 and
MPEG-2 have to be transcoded (no hardware block, or too slow in software).

Because of that, **enable transcode throttling** on the server (Dashboard →
Playback → Transcoding). Unthrottled, FFmpeg writes a whole film to a temp file
at ~16× realtime and the webview buffers its way into an OOM kill.

## Building from source

Needs an x86_64 Linux host, Node.js, and Docker — with `binfmt` QEMU emulation
for the ARM legs.

```sh
npm install

# All architectures, in parallel:
docker run --privileged --rm tonistiigi/binfmt --install arm64,arm
npm run build

# Single legs (Docker, clean-room):
npm run build:amd64     # deb + rpm + AppImage
npm run build:arm64     # deb (QEMU-emulated)
npm run build:armhf     # deb (QEMU-emulated)

# On the host, without Docker:
npm run build:native    # release bundle for this machine's arch
npm run dev             # debug build + hot reload
```

The amd64 leg is quick; the emulated ARM legs dominate because they compile ~500
crates under QEMU, and they are layer-cached so rebuilds are far cheaper than the
first pass. Artifacts land in `out/`. `scripts/build-all.mjs` runs the
`docker/Dockerfile.*` legs concurrently and normalizes deb dependencies
afterwards.

The two host-build commands need the dev packages the Docker images install:
`libgtk-3-dev`, `libwebkit2gtk-4.1-dev` and `libgstreamer1.0-dev` (aka
`gstreamer1-devel`), the last of which builds the subtitle tracer.

### Tests

Rust unit tests cover the CEC traffic parser, Wake-on-LAN framing, LAN discovery,
device-profile selection and the Wayland/X11 decision:

```sh
cd src && cargo test
```

The one `#[ignore]`d test needs a real Emby server (or a responder on udp/7359)
on the LAN.

### Repository layout

```
src/                    Tauri crate root (Cargo.toml, tauri.conf.json)
  code/                 Rust modules and every injected JS/HTML asset
    assets.rs           Serves the assets over the embyhost:// scheme
    cec/                HDMI-CEC input plugin and settings page
    deviceprofiles/     Per-device playback profiles (Pi, desktop)
    apphost.js          Server-reported identity; exit/shutdown/restart
    seekfix.js          Direct-play seek clamp fix
  gst/                  webkittextfix GStreamer tracer (built by build.rs)
  capabilities/         Tauri permission set for the remote Emby URL
  permissions/          Autogenerated per-command permissions
  gen/                  Tauri-generated schemas (gitignored)
  icons/                Bundle icons (regenerate with `npm run icon`)
docker/                 Clean-room build image per architecture
scripts/                Build orchestration
out/                    Built packages (gitignored)
```

## License

Emby and the Emby logo are trademarks of Emby Media.
