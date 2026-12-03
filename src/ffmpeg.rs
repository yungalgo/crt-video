use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::Deserialize;

use crate::renderer::InputColorSpec;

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
    pub is_vfr: bool,
    pub frame_count: Option<u64>,
    pub duration_seconds: Option<f64>,
    pub audio_codec: Option<String>,
    pub color: InputColorSpec,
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
    color_space: Option<String>,
    color_range: Option<String>,
    tags: Option<ProbeTags>,
    side_data_list: Option<Vec<ProbeSideData>>,
}

#[derive(Deserialize)]
struct ProbeTags {
    rotate: Option<String>,
}

#[derive(Deserialize)]
struct ProbeSideData {
    rotation: Option<f64>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

fn to_even(v: u32) -> u32 {
    let clamped = v.max(2);
    if clamped.is_multiple_of(2) {
        clamped
    } else {
        clamped + 1
    }
}

pub fn apply_rotation(width: u32, height: u32, degrees: f64) -> (u32, u32) {
    if !degrees.is_finite() {
        return (width, height);
    }
    let normalized = (degrees.abs().round() as u64) % 360;
    if normalized == 90 || normalized == 270 {
        (height, width)
    } else {
        (width, height)
    }
}

pub fn resolve_output_dimensions(
    src_w: u32,
    src_h: u32,
    req_w: Option<u32>,
    req_h: Option<u32>,
) -> (u32, u32) {
    let sw = src_w.max(2);
    let sh = src_h.max(2);
    match (req_w, req_h) {
        (None, None) => (to_even(sw), to_even(sh)),
        (Some(w), Some(h)) => (to_even(w), to_even(h)),
        (Some(w), None) => {
            let w = to_even(w);
            let h = ((sh as f64 * w as f64) / sw as f64).round() as u32;
            (w, to_even(h))
        }
        (None, Some(h)) => {
            let h = to_even(h);
            let w = ((sw as f64 * h as f64) / sh as f64).round() as u32;
            (to_even(w), h)
        }
    }
}

pub fn parse_frame_rate(raw: Option<&str>) -> (f64, String) {
    let fallback = (30.0, "30".to_string());
    let Some(rate) = raw else { return fallback };
    let mut parts = rate.trim().splitn(2, '/');
    let num: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let den: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    if !num.is_finite() || !den.is_finite() || num <= 0.0 || den <= 0.0 {
        return fallback;
    }
    let fps = num / den;
    let fps_rate = if num.fract() == 0.0 && den.fract() == 0.0 {
        if (den - 1.0).abs() < f64::EPSILON {
            format!("{}", num as u64)
        } else {
            format!("{}/{}", num as u64, den as u64)
        }
    } else {
        format!("{fps:.6}")
    };
    (fps, fps_rate)
}

pub fn probe_video(input: &Path) -> Result<VideoMetadata> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,nb_frames,duration,color_space,color_range:stream_tags=rotate:stream_side_data=rotation:format=duration",
            "-of",
            "json",
        ])
        .arg(input)
        .output()
        .context("Failed to execute ffprobe (is ffmpeg installed and on PATH?)")?;

    if !output.status.success() {
        bail!(
            "ffprobe failed for {}: {}",
            input.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let parsed: ProbeOutput =
        serde_json::from_slice(&output.stdout).context("Failed to parse ffprobe JSON")?;
    let streams = parsed.streams.unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
        .with_context(|| format!("No video stream found in {}", input.display()))?;

    let raw_w = video
        .width
        .filter(|&w| w > 0)
        .context("Video stream missing width")?;
    let raw_h = video
        .height
        .filter(|&h| h > 0)
        .context("Video stream missing height")?;
    let rotation = video
        .side_data_list
        .as_deref()
        .and_then(|list| list.iter().find_map(|d| d.rotation))
        .or_else(|| video.tags.as_ref()?.rotate.as_deref()?.parse().ok())
        .unwrap_or(0.0);
    let (width, height) = apply_rotation(raw_w, raw_h, rotation);

    let avg = video.avg_frame_rate.as_deref().filter(|r| *r != "0/0");
    let real = video.r_frame_rate.as_deref().filter(|r| *r != "0/0");
    let (fps, fps_rate) = parse_frame_rate(avg.or(real));
    let (r_fps, _) = parse_frame_rate(real.or(avg));
    let is_vfr = (fps - r_fps).abs() / fps.max(1.0) > 0.01;

    let frame_count = video
        .nb_frames
        .as_deref()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0);
    let duration_seconds = video
        .duration
        .as_deref()
        .or_else(|| parsed.format.as_ref()?.duration.as_deref())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);
    let audio_codec = streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .and_then(|s| s.codec_name.clone());
    let color = InputColorSpec {
        bt709: video.color_space.as_deref() == Some("bt709"),
        full_range: video.color_range.as_deref() == Some("pc"),
    };

    Ok(VideoMetadata {
        width,
        height,
        fps,
        fps_rate,
        is_vfr,
        frame_count,
        duration_seconds,
        audio_codec,
        color,
    })
}

pub struct DecodeConfig<'a> {
    pub input: &'a Path,
    pub start_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub scale: Option<(u32, u32)>,
    pub cfr_rate: Option<&'a str>,
    pub hwaccel: Option<&'a str>,
}

pub fn spawn_decoder(cfg: &DecodeConfig<'_>) -> Result<Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    if let Some(hw) = cfg.hwaccel
        && !hw.is_empty()
        && hw != "none"
    {
        cmd.args(["-hwaccel", hw]);
    }
    if let Some(start) = cfg.start_seconds {
        cmd.args(["-ss", &format!("{start:.6}")]);
    }
    cmd.arg("-i").arg(cfg.input);
    if let Some(dur) = cfg.duration_seconds {
        cmd.args(["-t", &format!("{dur:.6}")]);
    }

    let mut vf = Vec::new();
    if let Some((w, h)) = cfg.scale {
        vf.push(format!("scale={w}:{h}:flags=lanczos"));
    }
    if let Some(rate) = cfg.cfr_rate {
        vf.push(format!("fps={rate}"));
    }
    if !vf.is_empty() {
        cmd.args(["-vf", &vf.join(",")]);
    }

    cmd.args([
        "-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "yuv420p", "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .context("Failed to spawn ffmpeg decoder (is ffmpeg installed and on PATH?)")
}

pub struct EncodeConfig<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub width: u32,
    pub height: u32,
    pub fps_rate: &'a str,
    pub audio_codec: Option<&'a str>,
    pub start_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub encoder: &'a str,
    pub encode_preset: &'a str,
    pub crf: u8,
    pub pix_fmt: &'a str,
    pub audio_mode: AudioMode,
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
        "yuv420p",
        "-s",
        &format!("{}x{}", cfg.width, cfg.height),
        "-framerate",
        cfg.fps_rate,
        "-i",
        "pipe:0",
    ]);

    let include_audio = cfg.audio_mode != AudioMode::None && cfg.audio_codec.is_some();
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
            cmd.args(["-preset", cfg.encode_preset, "-crf", &cfg.crf.to_string()])
        }
        "h264_videotoolbox" | "hevc_videotoolbox" => cmd.args([
            "-q:v",
            &(100i32 - cfg.crf as i32 * 2).clamp(20, 95).to_string(),
        ]),
        "h264_nvenc" | "hevc_nvenc" => {
            cmd.args(["-rc", "vbr", "-cq", &cfg.crf.to_string(), "-b:v", "0"])
        }
        "h264_vaapi" | "hevc_vaapi" => cmd.args(["-qp", &cfg.crf.to_string()]),
        _ => &mut cmd,
    };

    cmd.args(["-pix_fmt", cfg.pix_fmt]);
    if matches!(
        cfg.output
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("mp4" | "m4v" | "mov")
    ) {
        cmd.args(["-movflags", "+faststart"]);
    }

    if include_audio {
        let can_copy = cfg
            .audio_codec
            .is_some_and(|c| matches!(c, "aac" | "mp3" | "alac" | "ac3" | "eac3"));
        let copy = match cfg.audio_mode {
            AudioMode::Copy => true,
            AudioMode::Aac | AudioMode::None => false,
            AudioMode::Auto => cfg.start_seconds.is_none() && can_copy,
        };
        if copy {
            cmd.args(["-c:a", "copy"]);
        } else {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        }
        if cfg.start_seconds.is_some() || cfg.duration_seconds.is_some() {
            cmd.arg("-shortest");
        }
    }

    cmd.arg(cfg.output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Failed to spawn ffmpeg encoder")
}
