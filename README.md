# crt-video

Offline GPU-accelerated CRT video filter written in Rust (`wgpu` + `ffmpeg`).

Adds curved CRT glass, phosphor trails, RGB convergence and halation, scanlines, shadow mask, vignette, and RF noise to any video while preserving original timing and audio.

| Original | CRT |
| :---: | :---: |
| ![Original](docs/demo-original.gif) | ![CRT](docs/demo-crt.gif) |

Runs natively on Metal, Vulkan, and DX12 (with software fallback via `--software-gpu`), hitting ~440 fps at 720p and ~190 fps at 1080p on Apple M3 Pro (`libx264 veryfast`).

## Why

Getting an authentic CRT look on a video is surprisingly hard. Most quick filters just slap flat scanlines over a rectangle, while the ones that actually nail the feel are trapped inside heavy setups:

- **Stock `ffmpeg` filters** are easy to script, but cannot reproduce real multi-pass phosphor trails, halation, or curved-glass optics.
- **Video editor plugins (After Effects, Resolve, Premiere)** can look great, but they are heavy GUI workflows that do not fit into scripts, batch jobs, or backend pipelines.
- **WebGL and emulator shaders** look authentic live, but turning them into deterministic offline video means fragile headless-browser or capture hacks that crawl and drop frames.

`crt-video` gives you the authentic multi-pass look without the heavyweight setup: one fast, repeatable CLI command (or Rust library) for retro game trailers, music and social clips, stylized UI demos (`--preset clean`), or automated video pipelines.

## Install

Requires `ffmpeg` and `ffprobe` on `PATH`, plus Rust 1.88+.

```sh
cargo install --git https://github.com/yungalgo/crt-video
```

Or build from source:

```sh
git clone https://github.com/yungalgo/crt-video.git
cd crt-video
cargo build --release
```

## Usage

```sh
# Default classic CRT look -> writes input-crt.mp4
crt-video input.mp4

# Pick a built-in preset
crt-video input.mp4 -o out.mp4 --preset subtle
crt-video input.mp4 -o out.mp4 --preset arcade
crt-video input.mp4 -o out.mp4 --preset clean

# Trim, resize, or change frame rate
crt-video input.mp4 -o clip.mp4 --start 10 --duration 5 --width 960 --fps 30

# Keep scanlines & blur consistent across 720p / 1080p / 4K
crt-video input-4k.mp4 -o out.mp4 --reference-height 720

# Hardware encoding (macOS VideoToolbox / NVIDIA NVENC)
crt-video input.mp4 -o out.mp4 --encoder h264_videotoolbox --hwaccel auto
crt-video input.mp4 -o out.mp4 --encoder h264_nvenc
```

## Presets & Config

Settings resolve in order: **preset -> JSON config -> CLI flags**. Each layer only overrides the fields it specifies.

| Preset | Look |
| :--- | :--- |
| `classic` *(default)* | Faithful `crtview` / `code4fukui` CRT look |
| `subtle` | Lighter curvature, gentler scanlines and phosphor glow |
| `arcade` | Deeper curvature, stronger shadow mask, bloom, and noise |
| `clean` | Neutral tint (`1,1,1`), static scanlines, no trails or noise (good for UI demos) |

Export any preset to a JSON config file, tweak what you want, and layer CLI overrides on top:

```sh
crt-video --preset classic --dump-preset > my-crt.json
crt-video input.mp4 --config my-crt.json --scanlines 0.75 --tint 1,1,1
```

## Options

Run `crt-video --help` for the full CLI reference. Core flags:

| Flag | Default | Notes |
| :--- | :--- | :--- |
| `-o, --output <PATH>` | `<input>-crt.mp4` | Output path |
| `--preset <NAME>` | `classic` | `classic`, `subtle`, `arcade`, `clean` |
| `-c, --config <FILE>` | — | Partial or full JSON override file |
| `--dump-preset` | `false` | Print resolved parameters as JSON and exit |
| `--start`, `--duration` | — | Trim clip in seconds |
| `--width`, `--height` | source | Resize (auto-computes even opposite dimension) |
| `--fps <FPS>` | source | Override output frame rate |
| `--encoder <CODEC>` | `libx264` | Any ffmpeg `-c:v` (`libx264`, `libx265`, `h264_videotoolbox`, `h264_nvenc`, `h264_vaapi`, ...) |
| `--encode-preset <NAME>` | `veryfast` | Speed preset for `libx264` / `libx265` |
| `--crf <N>` | `18` | Quality (`crf` for x264/x265, `cq` for NVENC, mapped to `-q:v` for VideoToolbox) |
| `--pix-fmt <FMT>` | `yuv420p` | Output pixel format |
| `--hwaccel <MODE>` | — | FFmpeg decode hwaccel (`auto`, `videotoolbox`, `cuda`, `vaapi`) |
| `--audio <MODE>` | `auto` | `auto` (lossless copy when compatible, else AAC 192k), `copy`, `aac`, `none` |
| `--software-gpu` | `false` | Force software fallback adapter (e.g. Mesa Lavapipe) |
| `-q, --quiet` | `false` | Suppress progress output |

<details>
<summary>All 20 CRT shader flags</summary>

| Flag | Classic | Description |
| :--- | :--- | :--- |
| `--curvature <F32>` | `0.6` | Barrel curvature (`0.0` = flat, `1.0` = full) |
| `--phosphor-decay <F32>` | `0.96` | Frame-to-frame phosphor trail retention (`0.0` = off) |
| `--phosphor-blend <F32>` | `0.32` | Persisted phosphor mix weight |
| `--aberration <F32>` | `1.0` | RGB convergence offset and horizontal wobble |
| `--ghosting <F32>` | `0.15` | Blurred RGB halation strength (`0.0` skips halation passes) |
| `--scanlines <F32>` | `1.0` | Scanline intensity (`0.0` = off) |
| `--scanline-density <F32>` | `1.5` | Scanline frequency |
| `--scanline-speed <F32>` | `6.0` | Vertical roll speed (`0.0` = static) |
| `--shadow-mask <F32>` | `0.23` | 3-pixel RGB triad mask strength |
| `--vignette <F32>` | `1.0` | Corner vignette intensity |
| `--noise <F32>` | `0.015` | Animated RF static noise |
| `--flicker <F32>` | `0.004` | Subtle brightness flicker |
| `--blur-radius <F32>` | `1.0` | Wide halation/phosphor blur radius in px |
| `--softness-radius <F32>` | `0.17` | Beam softness blur radius in px (`0.0` skips pass) |
| `--tint <R,G,B>` | `0.95,1.05,0.95` | RGB color balance (`1,1,1` for neutral) |
| `--brightness <F32>` | `1.25` | Pre-filmic gain |
| `--black-lift <F32>` | `0.02` | Dark-level phosphor floor |
| `--time-scale <F32>` | `1.5` | Global animation speed scale |
| `--bg-color <#RRGGBB>` | `#000000` | Border color outside curved screen |
| `--reference-height <PX>` | `0` (native) | Reference height for resolution-independent scanlines/blur |

</details>

## Library Usage

Embed the pipeline in Rust via `crt_video::process_video`, or drive `crt_video::renderer::CrtRenderer` directly on raw `yuv420p` frame buffers:

```rust
use std::path::PathBuf;
use crt_video::{ProcessJob, process_video};
use crt_video::ffmpeg::AudioMode;
use crt_video::params::{CrtParams, Preset};

let stats = process_video(&ProcessJob {
    input: PathBuf::from("input.mp4"),
    output: PathBuf::from("output.mp4"),
    params: CrtParams::from_preset(Preset::Classic),
    start_seconds: None,
    duration_seconds: None,
    width: None,
    height: None,
    fps: None,
    encoder: "libx264".into(),
    encode_preset: "veryfast".into(),
    crf: 18,
    pix_fmt: "yuv420p".into(),
    hwaccel: None,
    audio_mode: AudioMode::Auto,
    software_gpu: false,
    quiet: false,
})?;
```

## How It Works

`ffmpeg` decodes directly to raw `yuv420p` (handling rotation metadata, BT.709/full-range color, and VFR-to-CFR locking) into a bounded 3-thread pipeline (`decode -> GPU -> encode`). On the GPU, a fused 6-pass WGSL graph unpacks YUV, accumulates blurred phosphor persistence, applies softness, halation, curvature, scanlines, and filmic tonemapping, and packs back to `yuv420p` in a compute shader, keeping GPU execution overlapped with readback and avoiding CPU colorspace conversion.

## License & Credits

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

Shader math ported to WGSL from [`code4fukui/crt-filter`](https://github.com/code4fukui/crt-filter) (MIT), Mattias Gustavsson's [`crtview`](https://github.com/mattiasgustavsson/crtview) (MIT / Public Domain), and ultrabrite's PICO-8 CRT framework.
