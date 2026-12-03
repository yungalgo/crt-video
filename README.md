# crt-video

Fast, GPU-accelerated offline CRT video filter CLI built with Rust, `wgpu`, and `ffmpeg`.

Applies a multi-pass retro CRT pipeline—temporal phosphor persistence, asymmetric barrel curvature, drifting RGB halation/ghosting, convergence aberration, scanlines, shadow mask, filmic tonemapping, and subtle RF noise—directly to any video file while preserving exact frame timing and original audio.

## Requirements

- `ffmpeg` and `ffprobe` on `PATH`
- A `wgpu`-supported GPU (Metal on macOS, Vulkan on Linux/Windows, DX12 on Windows), or Mesa Lavapipe for headless CPU fallback (`--software-gpu`)

## Build

```sh
cargo build --release
```

The binary is written to `target/release/crt-video`.

## Usage

```sh
# Classic preset (default) -> writes input-crt.mp4
crt-video input.mp4

# Custom output path & preset
crt-video input.mp4 -o out.mp4 --preset subtle
crt-video input.mp4 -o out.mp4 --preset arcade

# Trim a clip
crt-video input.mp4 -o clip.mp4 --start 10 --duration 5

# Fine-tune individual CRT parameters
crt-video input.mp4 -o custom.mp4 \
  --curvature 0.5 \
  --scanlines 0.8 \
  --phosphor-decay 0.94 \
  --ghosting 0.12 \
  --aberration 0.8 \
  --shadow-mask 0.2 \
  --vignette 0.9 \
  --noise 0.01 \
  --flicker 0.003

# Resolution-independent scanlines & blur (consistent look across 720p / 1080p / 4K)
crt-video input-4k.mp4 -o out-4k.mp4 --reference-height 720

# Hardware-accelerated encoding on macOS
crt-video input.mp4 -o out.mp4 --encoder h264_videotoolbox
```

## Architecture

- **Direct OS pipes:** Streams raw RGBA frames directly `ffmpeg (decode) → crt-video (wgpu) → ffmpeg (encode + audio copy)` with a fixed frame buffer and zero intermediate temp files.
- **Zero-copy ping-pong pass graph:** Runs the multi-pass temporal phosphor accumulation, Gaussian halation blur, and final CRT shader in `wgpu` using ping-ponged accumulation textures (no extra copy pass) and native top-down output (no CPU vertical flip).
- **Double-buffered GPU readback:** Overlaps GPU shading of frame `N` with piping frame `N-1` into `ffmpeg`.

## License & Attribution

MIT License — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

The CRT shader math and multi-pass phosphor accumulation graph in `src/shaders.wgsl` are ported to WGSL from [`code4fukui/crt-filter`](https://github.com/code4fukui/crt-filter) (MIT), Mattias Gustavsson's [`crtview`](https://github.com/mattiasgustavsson/crtview) (MIT / Public Domain), and ultrabrite's PICO-8 CRT framework.
