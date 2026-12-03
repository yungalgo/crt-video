pub mod ffmpeg;
pub mod params;
pub mod renderer;

use std::fs;
use std::io::{BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::ffmpeg::{
    AudioMode, DecodeConfig, EncodeConfig, probe_video, resolve_output_dimensions, spawn_decoder,
    spawn_encoder,
};
use crate::params::CrtParams;
use crate::renderer::CrtRenderer;

const STDERR_CAP: usize = 16 * 1024;

pub struct ProcessJob {
    pub input: PathBuf,
    pub output: PathBuf,
    pub params: CrtParams,
    pub start_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub encoder: String,
    pub encode_preset: String,
    pub crf: u8,
    pub pix_fmt: String,
    pub hwaccel: Option<String>,
    pub audio_mode: AudioMode,
    pub software_gpu: bool,
    pub quiet: bool,
}

pub struct ProcessStats {
    pub frames: u64,
    pub elapsed: Duration,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub adapter_name: String,
    pub active_passes: usize,
}

pub fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).context("Failed reading decoded video frame from ffmpeg"),
        }
    }
    Ok(true)
}

pub fn paths_refer_to_same_file(input: &Path, output: &Path) -> bool {
    let Ok(canon_in) = fs::canonicalize(input) else {
        return false;
    };
    if let Ok(canon_out) = fs::canonicalize(output) {
        return canon_in == canon_out;
    }
    let Some(name) = output.file_name() else {
        return false;
    };
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::canonicalize(parent).is_ok_and(|p| p.join(name) == canon_in)
}

fn drain_capped(mut reader: impl Read) -> String {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    while let Ok(n) = reader.read(&mut tmp) {
        if n == 0 {
            break;
        }
        if out.len() < STDERR_CAP {
            let take = n.min(STDERR_CAP - out.len());
            out.extend_from_slice(&tmp[..take]);
        }
    }
    String::from_utf8_lossy(&out).trim().to_string()
}

/// Process a video through the CRT pass graph using a bounded 3-thread YUV420p pipeline:
/// `ffmpeg decode thread -> GPU shader/readback thread (wait_for) -> ffmpeg encode thread`,
/// with concurrent stderr drain threads to prevent Unix pipe saturation deadlocks.
pub fn process_video(job: &ProcessJob) -> Result<ProcessStats> {
    if !job.input.exists() {
        bail!("Input file does not exist: {}", job.input.display());
    }
    if paths_refer_to_same_file(&job.input, &job.output) {
        bail!(
            "Output path matches input path ({}); refusing to overwrite input in place",
            job.output.display()
        );
    }
    job.params.validate()?;
    if let Some(s) = job.start_seconds
        && (!s.is_finite() || s < 0.0)
    {
        bail!("Invalid --start value: {s} (must be >= 0)");
    }
    if let Some(d) = job.duration_seconds
        && (!d.is_finite() || d <= 0.0)
    {
        bail!("Invalid --duration value: {d} (must be > 0)");
    }
    if job.width == Some(0) || job.height == Some(0) {
        bail!("--width and --height must be > 0");
    }
    if let Some(parent) = job.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create output directory {}", parent.display()))?;
    }

    let meta = probe_video(&job.input)?;
    let (out_w, out_h) = resolve_output_dimensions(meta.width, meta.height, job.width, job.height);
    let scale = (out_w != meta.width || out_h != meta.height).then_some((out_w, out_h));
    let (out_fps, out_fps_rate) = match job.fps {
        Some(f) if f.is_finite() && f > 0.0 => (f, format!("{f:.6}")),
        Some(f) => bail!("Invalid --fps value: {f}"),
        None => (meta.fps, meta.fps_rate.clone()),
    };
    let cfr_rate = (job.fps.is_some() || meta.is_vfr).then_some(out_fps_rate.as_str());

    let expected_frames = match (
        job.duration_seconds,
        job.start_seconds,
        meta.duration_seconds,
        job.fps,
        meta.frame_count,
    ) {
        (Some(d), _, _, _, _) => Some((d * out_fps).round().max(1.0) as u64),
        (None, Some(s), Some(total), _, _) => {
            Some(((total - s).max(0.0) * out_fps).round().max(1.0) as u64)
        }
        (None, None, Some(total), Some(_), _) => Some((total * out_fps).round().max(1.0) as u64),
        _ => meta.frame_count,
    };

    let mut renderer = CrtRenderer::new(
        out_w,
        out_h,
        out_fps,
        job.params,
        meta.color,
        job.software_gpu,
    )?;
    let adapter_name = renderer.adapter_name().to_string();
    let active_passes = renderer.active_pass_count();
    let frame_bytes = renderer.yuv_frame_bytes();

    if !job.quiet {
        eprintln!(
            "[crt-video] {} ({out_w}x{out_h} @ {out_fps:.3} fps) -> {}",
            job.input.display(),
            job.output.display()
        );
        eprintln!("[crt-video] GPU: {adapter_name} ({active_passes} passes/frame, native YUV420p)");
    }

    let mut decoder = spawn_decoder(&DecodeConfig {
        input: &job.input,
        start_seconds: job.start_seconds,
        duration_seconds: job.duration_seconds,
        scale,
        cfr_rate,
        hwaccel: job.hwaccel.as_deref(),
    })?;
    let mut encoder = spawn_encoder(&EncodeConfig {
        input: &job.input,
        output: &job.output,
        width: out_w,
        height: out_h,
        fps_rate: &out_fps_rate,
        audio_codec: meta.audio_codec.as_deref(),
        start_seconds: job.start_seconds,
        duration_seconds: job.duration_seconds,
        encoder: &job.encoder,
        encode_preset: &job.encode_preset,
        crf: job.crf,
        pix_fmt: &job.pix_fmt,
        audio_mode: job.audio_mode,
    })?;

    let mut dec_stdout = decoder
        .stdout
        .take()
        .context("Missing decoder stdout pipe")?;
    let dec_stderr = decoder
        .stderr
        .take()
        .context("Missing decoder stderr pipe")?;
    let enc_stdin = encoder.stdin.take().context("Missing encoder stdin pipe")?;
    let enc_stderr = encoder
        .stderr
        .take()
        .context("Missing encoder stderr pipe")?;

    let started = Instant::now();
    let mut frames_rendered: u64 = 0;
    let (free_in_tx, free_in_rx) = mpsc::sync_channel::<Vec<u8>>(2);
    let (decoded_tx, decoded_rx) = mpsc::sync_channel::<(u64, Vec<u8>)>(2);
    let (free_out_tx, free_out_rx) = mpsc::sync_channel::<Vec<u8>>(2);
    let (encoded_tx, encoded_rx) = mpsc::sync_channel::<Vec<u8>>(2);
    for _ in 0..2 {
        free_in_tx.send(vec![0u8; frame_bytes]).ok();
        free_out_tx.send(vec![0u8; frame_bytes]).ok();
    }

    let (pipeline_res, dec_err_msg, enc_err_msg) = std::thread::scope(|scope| {
        let dec_err_h = scope.spawn(move || drain_capped(dec_stderr));
        let enc_err_h = scope.spawn(move || drain_capped(enc_stderr));

        let dec_h = scope.spawn(move || -> Result<()> {
            let mut idx = 0u64;
            while let Ok(mut buf) = free_in_rx.recv() {
                if !read_exact_or_eof(&mut dec_stdout, &mut buf)? {
                    break;
                }
                if decoded_tx.send((idx, buf)).is_err() {
                    break;
                }
                idx += 1;
            }
            Ok(())
        });

        let enc_h = scope.spawn(move || -> Result<()> {
            let mut writer = BufWriter::with_capacity(4 * 1024 * 1024, enc_stdin);
            while let Ok(buf) = encoded_rx.recv() {
                writer
                    .write_all(&buf)
                    .context("Failed writing rendered YUV420p frame to ffmpeg")?;
                let _ = free_out_tx.send(buf);
            }
            writer.flush()?;
            Ok(())
        });

        let gpu_res: Result<()> = (|| {
            let mut prev: Option<(usize, wgpu::SubmissionIndex)> = None;
            let flush_slot =
                |renderer: &CrtRenderer, slot: usize, sub: wgpu::SubmissionIndex| -> Result<()> {
                    let mut out_buf = free_out_rx
                        .recv()
                        .context("Encoder thread terminated unexpectedly")?;
                    renderer.readback_slot_into(slot, sub, &mut out_buf)?;
                    encoded_tx
                        .send(out_buf)
                        .context("Encoder channel closed unexpectedly")
                };
            for (frame_idx, in_buf) in decoded_rx {
                let slot = (frame_idx % 2) as usize;
                let sub = renderer.submit_yuv420(&in_buf, frame_idx, slot);
                let _ = free_in_tx.send(in_buf);
                if let Some((prev_slot, prev_sub)) = prev.replace((slot, sub)) {
                    flush_slot(&renderer, prev_slot, prev_sub)?;
                }
                frames_rendered += 1;

                if !job.quiet && frames_rendered.is_multiple_of(60) {
                    let fps = frames_rendered as f64 / started.elapsed().as_secs_f64().max(0.001);
                    match expected_frames {
                        Some(t) => eprint!(
                            "\r[crt-video] {frames_rendered}/{t} frames ({:.0}%) | {fps:.1} fps   ",
                            ((frames_rendered as f64 / t as f64) * 100.0).min(100.0)
                        ),
                        None => eprint!("\r[crt-video] {frames_rendered} frames | {fps:.1} fps   "),
                    }
                }
            }
            if let Some((last_slot, last_sub)) = prev {
                flush_slot(&renderer, last_slot, last_sub)?;
            }
            Ok(())
        })();

        drop(free_in_tx);
        drop(encoded_tx);
        let dec_res = dec_h
            .join()
            .map_err(|_| anyhow::anyhow!("Decoder thread panicked"))
            .and_then(|r| r);
        let enc_res = enc_h
            .join()
            .map_err(|_| anyhow::anyhow!("Encoder thread panicked"))
            .and_then(|r| r);
        let dec_err = dec_err_h.join().unwrap_or_default();
        let enc_err = enc_err_h.join().unwrap_or_default();
        (gpu_res.and(dec_res).and(enc_res), dec_err, enc_err)
    });

    let dec_status = decoder.wait()?;
    let enc_status = encoder.wait()?;

    if !enc_status.success() {
        let _ = fs::remove_file(&job.output);
        bail!("ffmpeg encoder failed ({enc_status}): {enc_err_msg}");
    }
    if !dec_status.success() {
        let _ = fs::remove_file(&job.output);
        bail!("ffmpeg decoder failed ({dec_status}): {dec_err_msg}");
    }
    if let Err(err) = pipeline_res {
        let _ = fs::remove_file(&job.output);
        return Err(err);
    }
    if frames_rendered == 0 {
        let _ = fs::remove_file(&job.output);
        bail!("No video frames decoded (check --start offset or input file)");
    }

    let elapsed = started.elapsed();
    if !job.quiet {
        let speed = frames_rendered as f64 / elapsed.as_secs_f64().max(0.001);
        eprintln!(
            "\r[crt-video] Done: {frames_rendered} frames in {:.2}s ({speed:.1} fps) -> {}",
            elapsed.as_secs_f64(),
            job.output.display()
        );
    }

    Ok(ProcessStats {
        frames: frames_rendered,
        elapsed,
        width: out_w,
        height: out_h,
        fps: out_fps,
        adapter_name,
        active_passes,
    })
}
