use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum AudioMode {
    /// Copy MP4-compatible audio streams losslessly; re-encode others to AAC 192k.
    Auto,
    /// Copy original audio stream losslessly without re-encoding.
    Copy,
    /// Re-encode audio to AAC 192k.
    Aac,
    /// Strip audio from output.
    None,
}

#[derive(Debug, Clone)]
pub struct VideoMetadata {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub fps_rate: String,
    pub frame_count: Option<u64>,
    pub duration_seconds: Option<f64>,
    pub audio_codec: Option<String>,
}

#[derive(Deserialize)]
struct ProbeOutput {
    streams: Option<Vec<ProbeStream>>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    nb_frames: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

fn parse_frame_rate(raw: Option<&str>) -> (f64, String) {
    let fallback = (30.0, "30".to_string());
    let Some(rate) = raw else { return fallback };
    let mut parts = rate.splitn(2, '/');
    let num: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let den: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    if !num.is_finite() || !den.is_finite() || num <= 0.0 || den <= 0.0 {
        return fallback;
    }
    let fps_rate = if (den - 1.0).abs() < f64::EPSILON {
        format!("{}", num as u64)
    } else {
        format!("{}/{}", num as u64, den as u64)
    };
    (num / den, fps_rate)
}

pub fn probe_video(input: &Path) -> Result<VideoMetadata> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,nb_frames,duration:format=duration",
            "-of",
            "json",
        ])
        .arg(input)
        .output()
        .context("Failed to execute ffprobe (is ffmpeg installed and on PATH?)")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed for {}: {}", input.display(), stderr.trim());
    }

    let parsed: ProbeOutput =
        serde_json::from_slice(&output.stdout).context("Failed to parse ffprobe JSON")?;
    let streams = parsed.streams.unwrap_or_default();

    let video = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
        .with_context(|| format!("No video stream found in {}", input.display()))?;

    let width = video.width.context("Video stream missing width")?;
    let height = video.height.context("Video stream missing height")?;
    let (fps, fps_rate) = parse_frame_rate(
        video
            .avg_frame_rate
            .as_deref()
            .filter(|r| *r != "0/0")
            .or(video.r_frame_rate.as_deref()),
    );
    let frame_count = video
        .nb_frames
        .as_deref()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0);
    let duration_seconds = video
        .duration
        .as_deref()
        .or_else(|| parsed.format.as_ref().and_then(|f| f.duration.as_deref()))
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);

    let audio_codec = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .and_then(|s| s.codec_name.clone());

    Ok(VideoMetadata {
        width,
        height,
        fps,
        fps_rate,
        frame_count,
        duration_seconds,
        audio_codec,
    })
}

pub fn spawn_decoder(
    input: &Path,
    start_seconds: Option<f64>,
    duration_seconds: Option<f64>,
) -> Result<Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    // Place -ss before -i for fast keyframe-accelerated accurate seeking.
    if let Some(start) = start_seconds {
        cmd.args(["-ss", &format!("{start:.6}")]);
    }
    cmd.arg("-i").arg(input);
    if let Some(dur) = duration_seconds {
        cmd.args(["-t", &format!("{dur:.6}")]);
    }
    cmd.args(["-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    cmd.spawn()
        .context("Failed to spawn ffmpeg decoder (is ffmpeg installed and on PATH?)")
}

pub struct EncodeConfig<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub meta: &'a VideoMetadata,
    pub start_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub encoder: &'a str,
    pub encode_preset: &'a str,
    pub crf: u8,
    pub audio_mode: AudioMode,
}

fn is_mp4_copy_compatible_audio(codec: &str) -> bool {
    matches!(codec, "aac" | "mp3" | "alac" | "ac3" | "eac3")
}

pub fn spawn_encoder(cfg: &EncodeConfig<'_>) -> Result<Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        &format!("{}x{}", cfg.meta.width, cfg.meta.height),
        "-framerate",
        &cfg.meta.fps_rate,
        "-i",
        "pipe:0",
    ]);

    let include_audio = cfg.audio_mode != AudioMode::None && cfg.meta.audio_codec.is_some();
    if include_audio {
        if let Some(start) = cfg.start_seconds {
            cmd.args(["-ss", &format!("{start:.6}")]);
        }
        cmd.arg("-i").arg(cfg.input);
        if let Some(dur) = cfg.duration_seconds {
            cmd.args(["-t", &format!("{dur:.6}")]);
        }
        cmd.args(["-map", "0:v:0", "-map", "1:a?"]);
    } else {
        cmd.args(["-map", "0:v:0", "-an"]);
    }

    cmd.args(["-c:v", cfg.encoder]);
    match cfg.encoder {
        "libx264" | "libx265" => {
            cmd.args(["-preset", cfg.encode_preset, "-crf", &cfg.crf.to_string()]);
        }
        "h264_videotoolbox" | "hevc_videotoolbox" => {
            // Map CRF roughly to VideoToolbox quality (1..100, higher is better).
            let q = (100i32 - (cfg.crf as i32 * 2)).clamp(20, 95);
            cmd.args(["-q:v", &q.to_string()]);
        }
        _ => {}
    }

    cmd.args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"]);

    if include_audio {
        let should_copy = match cfg.audio_mode {
            AudioMode::Copy => true,
            AudioMode::Aac => false,
            AudioMode::Auto => {
                cfg.start_seconds.is_none()
                    && cfg
                        .meta
                        .audio_codec
                        .as_deref()
                        .is_some_and(is_mp4_copy_compatible_audio)
            }
            AudioMode::None => false,
        };
        if should_copy {
            cmd.args(["-c:a", "copy"]);
        } else {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        }
        if cfg.start_seconds.is_some() || cfg.duration_seconds.is_some() {
            cmd.arg("-shortest");
        }
    }

    cmd.arg(cfg.output);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    cmd.spawn()
        .context("Failed to spawn ffmpeg encoder")
}
