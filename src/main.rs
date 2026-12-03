mod ffmpeg;
mod params;
mod renderer;

use std::io::{BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::ffmpeg::{AudioMode, EncodeConfig, probe_video, spawn_decoder, spawn_encoder};
use crate::params::{CrtParams, Preset, parse_hex_color};
use crate::renderer::CrtRenderer;

/// Fast GPU-accelerated offline CRT video filter CLI.
#[derive(Parser, Debug)]
#[command(name = "crt-video", version, about)]
struct Cli {
    /// Input video file (any format readable by ffmpeg).
    input: PathBuf,

    /// Output video path (default: <input>-crt.mp4).
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Visual preset.
    #[arg(long, value_enum, default_value_t = Preset::Classic)]
    preset: Preset,

    /// Start offset in seconds.
    #[arg(long)]
    start: Option<f64>,

    /// Clip duration in seconds.
    #[arg(long)]
    duration: Option<f64>,

    /// Barrel curvature blend (0.0 = flat, 0.6 = classic, 1.0 = full).
    #[arg(long)]
    curvature: Option<f32>,

    /// Temporal phosphor decay retention (0.0..1.0, classic = 0.96).
    #[arg(long)]
    phosphor_decay: Option<f32>,

    /// Persisted phosphor blend weight (0.0..1.0, classic = 0.32).
    #[arg(long)]
    phosphor_blend: Option<f32>,

    /// RGB convergence offset & wobble multiplier (0.0 = off, 1.0 = classic).
    #[arg(long)]
    aberration: Option<f32>,

    /// Blurred RGB ghosting/halation intensity (0.0 = off, 0.15 = classic).
    #[arg(long)]
    ghosting: Option<f32>,

    /// Scanline intensity (0.0 = off, 1.0 = classic).
    #[arg(long)]
    scanlines: Option<f32>,

    /// Vertical shadow mask strength (0.0 = off, 0.23 = classic).
    #[arg(long)]
    shadow_mask: Option<f32>,

    /// Vignette intensity (0.0 = off, 1.0 = classic).
    #[arg(long)]
    vignette: Option<f32>,

    /// RF noise intensity (0.0 = off, 0.015 = classic).
    #[arg(long)]
    noise: Option<f32>,

    /// Subtle brightness flicker amplitude (0.0 = off, 0.004 = classic).
    #[arg(long)]
    flicker: Option<f32>,

    /// Border background hex color outside curved screen (default: #000000).
    #[arg(long)]
    bg_color: Option<String>,

    /// Optional reference height (e.g. 720 or 1080) for resolution-independent scanlines/blur.
    #[arg(long)]
    reference_height: Option<f32>,

    /// Video encoder passed to ffmpeg (-c:v).
    #[arg(long, default_value = "libx264")]
    encoder: String,

    /// Encoder preset (used with libx264 / libx265).
    #[arg(long, default_value = "veryfast")]
    encode_preset: String,

    /// Constant rate factor (lower = higher quality).
    #[arg(long, default_value_t = 18)]
    crf: u8,

    /// Audio handling mode.
    #[arg(long, value_enum, default_value_t = AudioMode::Auto)]
    audio: AudioMode,

    /// Force software fallback GPU adapter (e.g. Lavapipe) instead of hardware GPU.
    #[arg(long)]
    software_gpu: bool,

    /// Suppress progress output.
    #[arg(short, long)]
    quiet: bool,
}

fn default_output_path(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{stem}-crt.mp4"))
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(false);
                }
                // Trailing partial bytes at EOF (ignore gracefully).
                return Ok(false);
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).context("Failed reading decoded RGBA frame from ffmpeg"),
        }
    }
    Ok(true)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if !cli.input.exists() {
        bail!("Input file does not exist: {}", cli.input.display());
    }

    let output_path = cli.output.unwrap_or_else(|| default_output_path(&cli.input));
    let mut params = CrtParams::from_preset(cli.preset);
    if let Some(v) = cli.curvature {
        params.curvature = v;
    }
    if let Some(v) = cli.phosphor_decay {
        params.phosphor_decay = v;
    }
    if let Some(v) = cli.phosphor_blend {
        params.phosphor_blend = v;
    }
    if let Some(v) = cli.aberration {
        params.aberration = v;
    }
    if let Some(v) = cli.ghosting {
        params.ghosting = v;
    }
    if let Some(v) = cli.scanlines {
        params.scanlines = v;
    }
    if let Some(v) = cli.shadow_mask {
        params.shadow_mask = v;
    }
    if let Some(v) = cli.vignette {
        params.vignette = v;
    }
    if let Some(v) = cli.noise {
        params.noise = v;
    }
    if let Some(v) = cli.flicker {
        params.flicker = v;
    }
    if let Some(hex) = &cli.bg_color {
        params.bg_color = parse_hex_color(hex)?;
    }
    if let Some(v) = cli.reference_height {
        params.reference_height = v;
    }

    let meta = probe_video(&cli.input)?;
    let expected_frames = match (cli.duration, cli.start, meta.duration_seconds, meta.frame_count) {
        (Some(d), _, _, _) => Some((d * meta.fps).round().max(1.0) as u64),
        (None, Some(s), Some(total), _) => {
            Some(((total - s).max(0.0) * meta.fps).round().max(1.0) as u64)
        }
        _ => meta.frame_count,
    };

    let mut renderer = CrtRenderer::new(
        meta.width,
        meta.height,
        meta.fps,
        params,
        cli.software_gpu,
    )?;

    if !cli.quiet {
        eprintln!(
            "[crt-video] {} ({}x{} @ {:.3} fps) -> {}",
            cli.input.display(),
            meta.width,
            meta.height,
            meta.fps,
            output_path.display()
        );
        eprintln!("[crt-video] GPU: {}", renderer.adapter_name());
    }

    let mut decoder = spawn_decoder(&cli.input, cli.start, cli.duration)?;
    let mut encoder = spawn_encoder(&EncodeConfig {
        input: &cli.input,
        output: &output_path,
        meta: &meta,
        start_seconds: cli.start,
        duration_seconds: cli.duration,
        encoder: &cli.encoder,
        encode_preset: &cli.encode_preset,
        crf: cli.crf,
        audio_mode: cli.audio,
    })?;

    let mut dec_stdout = decoder
        .stdout
        .take()
        .context("Missing decoder stdout pipe")?;
    let enc_stdin = encoder
        .stdin
        .take()
        .context("Missing encoder stdin pipe")?;
    let mut enc_writer = BufWriter::with_capacity(4 * 1024 * 1024, enc_stdin);

    let frame_bytes = meta.width as usize * meta.height as usize * 4;
    let mut frame_buf = vec![0u8; frame_bytes];
    let started = Instant::now();
    let mut frames_rendered: u64 = 0;

    // Double-buffered readback: submit frame N into slot N%2, while reading back frame N-1 from previous slot.
    let mut prev_slot: Option<usize> = None;

    while read_exact_or_eof(&mut dec_stdout, &mut frame_buf)? {
        let cur_slot = (frames_rendered % 2) as usize;
        renderer.submit_frame(&frame_buf, frames_rendered, cur_slot);

        if let Some(ready_slot) = prev_slot {
            renderer.readback_slot(ready_slot, &mut enc_writer)?;
        }
        prev_slot = Some(cur_slot);
        frames_rendered += 1;

        if !cli.quiet && frames_rendered % 60 == 0 {
            let elapsed = started.elapsed().as_secs_f64();
            let speed_fps = frames_rendered as f64 / elapsed.max(0.001);
            if let Some(total) = expected_frames {
                let pct = ((frames_rendered as f64 / total as f64) * 100.0).min(100.0);
                eprint!(
                    "\r[crt-video] {frames_rendered}/{total} frames ({pct:.0}%) | {speed_fps:.1} fps   "
                );
            } else {
                eprint!("\r[crt-video] {frames_rendered} frames | {speed_fps:.1} fps   ");
            }
        }
    }

    if let Some(last_slot) = prev_slot {
        renderer.readback_slot(last_slot, &mut enc_writer)?;
    }

    enc_writer.flush()?;
    drop(enc_writer);

    let dec_out = decoder.wait_with_output()?;
    let enc_out = encoder.wait_with_output()?;

    if !dec_out.status.success() {
        bail!(
            "ffmpeg decoder failed ({}): {}",
            dec_out.status,
            String::from_utf8_lossy(&dec_out.stderr).trim()
        );
    }
    if !enc_out.status.success() {
        bail!(
            "ffmpeg encoder failed ({}): {}",
            enc_out.status,
            String::from_utf8_lossy(&enc_out.stderr).trim()
        );
    }

    if !cli.quiet {
        let elapsed = started.elapsed().as_secs_f64();
        let speed_fps = frames_rendered as f64 / elapsed.max(0.001);
        eprintln!(
            "\r[crt-video] Done: {frames_rendered} frames in {elapsed:.2}s ({speed_fps:.1} fps) -> {}",
            output_path.display()
        );
    }

    Ok(())
}
