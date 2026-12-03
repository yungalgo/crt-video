use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Parser;
use crt_video::ffmpeg::AudioMode;
use crt_video::params::{CrtParams, CrtParamsPatch, Preset, parse_hex_color, parse_rgb_triple};
use crt_video::{ProcessJob, process_video};

/// Fast GPU-accelerated offline CRT video filter CLI.
#[derive(Parser, Debug)]
#[command(name = "crt-video", version, about)]
struct Cli {
    /// Input video file (any format readable by ffmpeg).
    #[arg(required_unless_present = "dump_preset")]
    input: Option<PathBuf>,

    /// Output video path (default: <input>-crt.mp4).
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Built-in visual preset (Layer 1 defaults).
    #[arg(long, value_enum, default_value_t = Preset::Classic)]
    preset: Preset,

    /// Optional JSON config file overriding the preset (Layer 2).
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Print the resolved CRT parameters as JSON and exit (great for creating custom configs).
    #[arg(long)]
    dump_preset: bool,

    // --- Trim & Output Geometry ---
    /// Start offset in seconds.
    #[arg(long)]
    start: Option<f64>,

    /// Clip duration in seconds.
    #[arg(long)]
    duration: Option<f64>,

    /// Output width in pixels (maintains aspect ratio if --height is omitted).
    #[arg(long)]
    width: Option<u32>,

    /// Output height in pixels (maintains aspect ratio if --width is omitted).
    #[arg(long)]
    height: Option<u32>,

    /// Override output frame rate (e.g. 24, 30, 60).
    #[arg(long)]
    fps: Option<f64>,

    // --- CRT Shader Overrides (Layer 3) ---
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

    /// Scanline density factor (classic = 1.5).
    #[arg(long)]
    scanline_density: Option<f32>,

    /// Scanline roll speed (classic = 6.0; 0.0 = static).
    #[arg(long)]
    scanline_speed: Option<f32>,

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

    /// Wide halation/phosphor Gaussian blur radius in pixels (0.0 = off, 1.0 = classic).
    #[arg(long)]
    blur_radius: Option<f32>,

    /// Beam softness blur radius in pixels (0.0 = off, 0.17 = classic).
    #[arg(long)]
    softness_radius: Option<f32>,

    /// RGB phosphor color tint as R,G,B floats (classic = 0.95,1.05,0.95; neutral = 1,1,1).
    #[arg(long)]
    tint: Option<String>,

    /// Pre-filmic brightness gain (classic = 1.25).
    #[arg(long)]
    brightness: Option<f32>,

    /// Dark-level phosphor floor lift (classic = 0.02).
    #[arg(long)]
    black_lift: Option<f32>,

    /// Global shader animation speed scale (classic = 1.5).
    #[arg(long)]
    time_scale: Option<f32>,

    /// Border background hex color outside curved screen (default: #000000).
    #[arg(long)]
    bg_color: Option<String>,

    /// Optional reference height (e.g. 720 or 1080) for resolution-independent scanlines/blur.
    #[arg(long)]
    reference_height: Option<f32>,

    // --- Encoding & Runtime ---
    /// Video encoder passed to ffmpeg (-c:v, e.g. libx264, h264_videotoolbox, h264_nvenc).
    #[arg(long, default_value = "libx264")]
    encoder: String,

    /// Encoder speed preset (used with libx264 / libx265).
    #[arg(long, default_value = "veryfast")]
    encode_preset: String,

    /// Quality factor (CRF for x264/x265, CQ for NVENC, mapped to -q:v for VideoToolbox).
    #[arg(long, default_value_t = 18)]
    crf: u8,

    /// Output pixel format passed to ffmpeg (-pix_fmt).
    #[arg(long, default_value = "yuv420p")]
    pix_fmt: String,

    /// Optional ffmpeg hardware decoder acceleration (e.g. auto, videotoolbox, cuda, vaapi).
    #[arg(long)]
    hwaccel: Option<String>,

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

fn resolve_params(cli: &Cli) -> Result<CrtParams> {
    // Layer 1: Preset baseline
    let mut params = CrtParams::from_preset(cli.preset);

    // Layer 2: Optional JSON config file
    if let Some(config_path) = &cli.config {
        let patch = CrtParamsPatch::from_json_file(config_path)?;
        params.apply_patch(&patch);
    }

    // Layer 3: Explicit CLI flag overrides
    let cli_patch = CrtParamsPatch {
        curvature: cli.curvature,
        phosphor_decay: cli.phosphor_decay,
        phosphor_blend: cli.phosphor_blend,
        aberration: cli.aberration,
        ghosting: cli.ghosting,
        scanlines: cli.scanlines,
        scanline_density: cli.scanline_density,
        scanline_speed: cli.scanline_speed,
        shadow_mask: cli.shadow_mask,
        vignette: cli.vignette,
        noise: cli.noise,
        flicker: cli.flicker,
        blur_radius: cli.blur_radius,
        softness_radius: cli.softness_radius,
        tint: cli.tint.as_deref().map(parse_rgb_triple).transpose()?,
        brightness: cli.brightness,
        black_lift: cli.black_lift,
        time_scale: cli.time_scale,
        bg_color: cli.bg_color.as_deref().map(parse_hex_color).transpose()?,
        reference_height: cli.reference_height,
    };
    params.apply_patch(&cli_patch);
    Ok(params)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let params = resolve_params(&cli)?;
    params.validate()?;

    if cli.dump_preset {
        println!("{}", serde_json::to_string_pretty(&params)?);
        return Ok(());
    }

    let Some(input) = cli.input else {
        bail!("Missing required <INPUT> video file");
    };
    let output = cli.output.unwrap_or_else(|| default_output_path(&input));

    process_video(&ProcessJob {
        input,
        output,
        params,
        start_seconds: cli.start,
        duration_seconds: cli.duration,
        width: cli.width,
        height: cli.height,
        fps: cli.fps,
        encoder: cli.encoder,
        encode_preset: cli.encode_preset,
        crf: cli.crf,
        pix_fmt: cli.pix_fmt,
        hwaccel: cli.hwaccel,
        audio_mode: cli.audio,
        software_gpu: cli.software_gpu,
        quiet: cli.quiet,
    })?;

    Ok(())
}
