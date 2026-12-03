use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Parser;
use crt_video::ffmpeg::AudioMode;
use crt_video::params::{CrtParams, CrtParamsPatch, Preset};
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

    /// Individual CRT shader overrides (Layer 3).
    #[command(flatten)]
    overrides: CrtParamsPatch,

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
    input
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!("{stem}-crt.mp4"))
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut params = CrtParams::from_preset(cli.preset);
    if let Some(config_path) = &cli.config {
        params.apply_patch(&CrtParamsPatch::from_json_file(config_path)?);
    }
    params.apply_patch(&cli.overrides);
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
