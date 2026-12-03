# crt-video

Fast, GPU-accelerated offline CRT video filter CLI and Rust library powered by `wgpu` and `ffmpeg`.

Applies a multi-pass retro CRT pipeline—temporal phosphor persistence, asymmetric barrel curvature, drifting RGB halation/ghosting, convergence aberration, scanlines, shadow mask, filmic tonemapping, and RF noise—directly to any video file while preserving exact timing and original audio.

| Original | With `crt-video` |
| :---: | :---: |
| ![Original](docs/demo-original.gif) | ![With crt-video](docs/demo-crt.gif) |

## Highlights

- **Real GPU acceleration, zero `xvfb` / browser / Node bloat:** Runs natively on Metal (macOS), Vulkan (Linux/Windows), and DX12 (Windows), with automatic software fallback via Mesa Lavapipe (`--software-gpu`) on headless Linux servers.
- **Faster than real-time:** ~250+ fps at 720p on Apple M3 Pro (Metal) with `libx264` CRF 18 using a 5-tap hardware-linear Gaussian blur, ping-pong phosphor accumulation, conditional pass skipping, and a bounded 3-thread `decode → GPU → encode` pipeline.
- **Opinionated defaults, every knob movable:** 3-layer override system (`--preset` → `--config file.json` → CLI flags), plus output scaling (`--width`/`--height`), `--fps`, rotation-aware phone video handling, and single-pass lossless audio copy (`-c:a copy`).
- **Dual CLI + Rust library:** Use `crt-video` from the command line or embed `crt_video::CrtRenderer` / `crt_video::process_video` directly in Rust apps.

## Requirements

- `ffmpeg` and `ffprobe` on `PATH`
- Rust 1.88+ (edition 2024) to build from source

## Install / Build

```sh
git clone https://github.com/yungalgo/crt-video.git
cd crt-video
cargo build --release
```

The binary is built at `target/release/crt-video` (or install to Cargo's bin dir with `cargo install --path .`).

## Quick Start

```sh
# Apply the default classic CRT look -> writes input-crt.mp4
crt-video input.mp4

# Pick a built-in preset
crt-video input.mp4 -o subtle.mp4 --preset subtle
crt-video input.mp4 -o arcade.mp4 --preset arcade
crt-video input.mp4 -o clean.mp4  --preset clean

# Trim and resize on the fly
crt-video input.mp4 -o clip.mp4 --start 10 --duration 5 --width 960 --fps 30

# Keep scanlines & blur visually consistent across 720p / 1080p / 4K
crt-video input-4k.mp4 -o out-4k.mp4 --reference-height 720

# Hardware-accelerated encoding (macOS Metal VideoToolbox / NVIDIA NVENC)
crt-video input.mp4 -o out.mp4 --encoder h264_videotoolbox --hwaccel auto
crt-video input.mp4 -o out.mp4 --encoder h264_nvenc
```

## 3-Layer Configuration (Presets → JSON Config → CLI Flags)

Parameters resolve in three layers, where each layer only overrides the fields it specifies:

1. **Preset (`--preset`)** — opinionated defaults:
   - `classic` *(default)*: faithful `code4fukui` / Mattias Gustavsson `crtview` look
   - `subtle`: gentler curvature, scanlines, and phosphor persistence
   - `arcade`: deeper curvature, stronger shadow mask, heavier glow & noise
   - `clean`: neutral color tint (`1,1,1`), zero RF noise/flicker, skips phosphor passes (`3 passes/frame`) — great for UI demos
2. **JSON config (`--config my-crt.json`)** — partial or full JSON object overriding the preset.
3. **CLI flags** — fine-tune any individual parameter on top of the config.

Export any preset to a starter JSON file, tweak only what you want, and reuse it:

```sh
crt-video --preset classic --dump-preset > my-crt.json
crt-video input.mp4 --config my-crt.json --scanlines 0.75 --tint 1,1,1
```

## CLI Reference

### Geometry, Trim & Encoding

| Flag | Default | Description |
| :--- | :--- | :--- |
| `-o, --output <PATH>` | `<input>-crt.mp4` | Output video path |
| `--preset <NAME>` | `classic` | `classic`, `subtle`, `arcade`, or `clean` |
| `-c, --config <FILE>` | — | JSON config file with partial or full parameter overrides |
| `--dump-preset` | `false` | Print resolved parameters as JSON and exit |
| `--start <SEC>` | — | Start offset in seconds (fast keyframe-accurate seek) |
| `--duration <SEC>` | — | Clip duration in seconds |
| `--width <PX>` | source | Output width (auto-computes even height if `--height` omitted) |
| `--height <PX>` | source | Output height (auto-computes even width if `--width` omitted) |
| `--fps <FPS>` | source | Override output frame rate |
| `--encoder <CODEC>` | `libx264` | FFmpeg video encoder (`libx264`, `libx265`, `h264_videotoolbox`, `h264_nvenc`, `h264_vaapi`, …) |
| `--encode-preset <NAME>` | `veryfast` | Speed preset for `libx264` / `libx265` |
| `--crf <N>` | `18` | Quality factor (CRF for x264/x265, CQ for NVENC, mapped to `-q:v` for VideoToolbox) |
| `--pix-fmt <FMT>` | `yuv420p` | Output pixel format |
| `--hwaccel <MODE>` | — | FFmpeg decode hardware acceleration (`auto`, `videotoolbox`, `cuda`, `vaapi`) |
| `--audio <MODE>` | `auto` | `auto` (lossless copy when MP4-compatible, else AAC 192k), `copy`, `aac`, `none` |
| `--software-gpu` | `false` | Force software fallback GPU adapter (e.g. Lavapipe) |
| `-q, --quiet` | `false` | Suppress progress output |

### CRT Shader Parameters

| Flag | Classic Default | Description |
| :--- | :--- | :--- |
| `--curvature <F32>` | `0.6` | Barrel curvature blend (`0.0` = flat, `1.0` = full curve) |
| `--phosphor-decay <F32>` | `0.96` | Frame-to-frame phosphor trail retention (`0.0` disables trails) |
| `--phosphor-blend <F32>` | `0.32` | Persisted phosphor mix weight |
| `--aberration <F32>` | `1.0` | RGB convergence offset and horizontal wobble multiplier |
| `--ghosting <F32>` | `0.15` | Blurred RGB halation/ghosting strength (`0.0` skips halation blur passes) |
| `--scanlines <F32>` | `1.0` | Scanline depth (`0.0` = off) |
| `--scanline-density <F32>` | `1.5` | Scanline frequency factor |
| `--scanline-speed <F32>` | `6.0` | Vertical scanline roll speed (`0.0` = stationary) |
| `--shadow-mask <F32>` | `0.23` | Vertical 3-pixel RGB triad shadow mask strength |
| `--vignette <F32>` | `1.0` | Corner vignette intensity |
| `--noise <F32>` | `0.015` | Animated RF static noise intensity |
| `--flicker <F32>` | `0.004` | Subtle 50 rad/s brightness flicker amplitude |
| `--blur-radius <F32>` | `1.0` | Wide halation/phosphor blur radius in pixels |
| `--softness-radius <F32>` | `0.17` | Beam softness blur radius in pixels (`0.0` skips softness blur passes) |
| `--tint <R,G,B>` | `0.95,1.05,0.95` | RGB phosphor color balance (`1,1,1` for neutral) |
| `--brightness <F32>` | `1.25` | Pre-filmic linear brightness gain |
| `--black-lift <F32>` | `0.02` | Dark-level phosphor floor lift |
| `--time-scale <F32>` | `1.5` | Global shader animation clock scale |
| `--bg-color <#RRGGBB>` | `#000000` | Outer curved border color |
| `--reference-height <PX>` | `0` (native) | Reference height for resolution-independent scanlines & blur |

## Using as a Rust Library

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

Or use `crt_video::renderer::CrtRenderer` directly on raw RGBA frame buffers.

## How It Works

1. **Bounded 3-thread pipeline:** A decode thread reads raw RGBA frames from `ffmpeg`, the main thread runs the `wgpu` shader graph with double-buffered staging readback, and an encode thread streams frames straight into `ffmpeg` (with 4 recycled buffers total for flat memory usage and zero temp files).
2. **Optimized pass graph:** Uses a mathematically exact 5-tap hardware-linear Gaussian blur (44% fewer texture fetches than 9-tap), ping-ponged accumulation textures (no copy pass), native top-down coordinate mapping (no CPU vertical flip), and dynamic pass skipping whenever phosphor persistence, softness blur, or halation are set to `0`.

## License & Attribution

MIT License — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

The CRT shader math and multi-pass phosphor accumulation graph in [`src/shaders.wgsl`](src/shaders.wgsl) are ported to WGSL from [`code4fukui/crt-filter`](https://github.com/code4fukui/crt-filter) (MIT), Mattias Gustavsson's [`crtview`](https://github.com/mattiasgustavsson/crtview) (MIT / Public Domain), and ultrabrite's PICO-8 CRT framework.
