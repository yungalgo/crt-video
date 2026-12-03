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

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).context("Failed reading decoded RGBA frame from ffmpeg"),
        }
    }
    Ok(true)
}

fn paths_refer_to_same_file(input: &Path, output: &Path) -> bool {
    let Ok(canon_in) = fs::canonicalize(input) else {
        return false;
    };
    if let Ok(canon_out) = fs::canonicalize(output) {
        return canon_in == canon_out;
    }
    let Some(file_name) = output.file_name() else {
        return false;
    };
    let parent = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::canonicalize(parent)
        .map(|p| p.join(file_name) == canon_in)
        .unwrap_or(false)
}

fn pix_fmt_requires_even_dimensions(pix_fmt: &str) -> bool {
    pix_fmt.starts_with("yuv420") || pix_fmt.starts_with("nv12") || pix_fmt.starts_with("nv21")
}

/// Process a video through the CRT pass graph using a bounded 3-thread pipeline:
/// `ffmpeg decode thread -> GPU shader/readback thread -> ffmpeg encode thread`.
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

    if let Some(start) = job.start_seconds
        && (!start.is_finite() || start < 0.0)
    {
        bail!("Invalid --start value: {start} (must be >= 0)");
    }
    if let Some(dur) = job.duration_seconds
        && (!dur.is_finite() || dur <= 0.0)
    {
        bail!("Invalid --duration value: {dur} (must be > 0)");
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
    let require_even = pix_fmt_requires_even_dimensions(&job.pix_fmt);
    let (out_w, out_h) =
        resolve_output_dimensions(meta.width, meta.height, job.width, job.height, require_even);
    let scale = (out_w != meta.width || out_h != meta.height).then_some((out_w, out_h));

    let (out_fps, out_fps_rate) = match job.fps {
        Some(f) if f.is_finite() && f > 0.0 => (f, format!("{f:.6}")),
        Some(f) => bail!("Invalid --fps value: {f}"),
        None => (meta.fps, meta.fps_rate.clone()),
    };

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

    let mut renderer = CrtRenderer::new(out_w, out_h, out_fps, job.params, job.software_gpu)?;
    let adapter_name = renderer.adapter_name().to_string();
    let active_passes = renderer.active_pass_count();

    if !job.quiet {
        eprintln!(
            "[crt-video] {} ({}x{} @ {:.3} fps) -> {}",
            job.input.display(),
            out_w,
            out_h,
            out_fps,
            job.output.display()
        );
        eprintln!("[crt-video] GPU: {adapter_name} ({active_passes} passes/frame)");
    }

    let mut decoder = spawn_decoder(&DecodeConfig {
        input: &job.input,
        start_seconds: job.start_seconds,
        duration_seconds: job.duration_seconds,
        scale,
        fps_override: job.fps,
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
    let enc_stdin = encoder.stdin.take().context("Missing encoder stdin pipe")?;

    let frame_bytes = out_w as usize * out_h as usize * 4;
    let started = Instant::now();
    let mut frames_rendered: u64 = 0;

    // Bounded buffer pools: 2 recycled input frames + 2 recycled output frames -> flat RAM.
    let (free_in_tx, free_in_rx) = mpsc::sync_channel::<Vec<u8>>(2);
    let (decoded_tx, decoded_rx) = mpsc::sync_channel::<(u64, Vec<u8>)>(2);
    let (free_out_tx, free_out_rx) = mpsc::sync_channel::<Vec<u8>>(2);
    let (encoded_tx, encoded_rx) = mpsc::sync_channel::<Vec<u8>>(2);

    for _ in 0..2 {
        free_in_tx.send(vec![0u8; frame_bytes]).ok();
        free_out_tx.send(vec![0u8; frame_bytes]).ok();
    }

    let pipeline_result: Result<()> = std::thread::scope(|scope| {
        // Stage 1: Decode thread reads raw RGBA frames from ffmpeg stdout.
        let dec_handle = scope.spawn(move || -> Result<()> {
            let mut idx: u64 = 0;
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

        // Stage 3: Encode thread writes shaded RGBA frames into ffmpeg stdin.
        let enc_handle = scope.spawn(move || -> Result<()> {
            let mut enc_writer = BufWriter::with_capacity(4 * 1024 * 1024, enc_stdin);
            while let Ok(buf) = encoded_rx.recv() {
                enc_writer
                    .write_all(&buf)
                    .context("Failed writing rendered RGBA frame to ffmpeg")?;
                let _ = free_out_tx.send(buf);
            }
            enc_writer.flush()?;
            Ok(())
        });

        // Stage 2 (Main thread): GPU shader submission + double-buffered staging readback.
        let gpu_res: Result<()> = (|| {
            let mut prev_slot: Option<usize> = None;

            for (frame_idx, in_buf) in decoded_rx {
                let cur_slot = (frame_idx % 2) as usize;
                renderer.submit_frame(&in_buf, frame_idx, cur_slot);
                let _ = free_in_tx.send(in_buf);

                if let Some(ready_slot) = prev_slot {
                    let mut out_buf = free_out_rx
                        .recv()
                        .context("Encoder thread terminated unexpectedly")?;
                    renderer.readback_slot_into(ready_slot, &mut out_buf)?;
                    encoded_tx
                        .send(out_buf)
                        .context("Encoder channel closed unexpectedly")?;
                }
                prev_slot = Some(cur_slot);
                frames_rendered += 1;

                if !job.quiet && frames_rendered.is_multiple_of(60) {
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
                let mut out_buf = free_out_rx
                    .recv()
                    .context("Encoder thread terminated before final frame")?;
                renderer.readback_slot_into(last_slot, &mut out_buf)?;
                encoded_tx
                    .send(out_buf)
                    .context("Encoder channel closed before final frame")?;
            }
            Ok(())
        })();

        // Signal both worker threads to wind down cleanly before joining.
        drop(free_in_tx);
        drop(encoded_tx);

        let dec_res = dec_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Decoder thread panicked"))?;
        let enc_res = enc_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Encoder thread panicked"))?;

        gpu_res?;
        dec_res?;
        enc_res?;
        Ok(())
    });

    let dec_out = decoder.wait_with_output()?;
    let enc_out = encoder.wait_with_output()?;

    // Surface ffmpeg encoder stderr first (an encoder exit causes a secondary BrokenPipe in the decoder).
    if !enc_out.status.success() {
        let _ = fs::remove_file(&job.output);
        bail!(
            "ffmpeg encoder failed ({}): {}",
            enc_out.status,
            String::from_utf8_lossy(&enc_out.stderr).trim()
        );
    }
    if !dec_out.status.success() {
        let _ = fs::remove_file(&job.output);
        bail!(
            "ffmpeg decoder failed ({}): {}",
            dec_out.status,
            String::from_utf8_lossy(&dec_out.stderr).trim()
        );
    }
    if let Err(err) = pipeline_result {
        let _ = fs::remove_file(&job.output);
        return Err(err);
    }
    if frames_rendered == 0 {
        let _ = fs::remove_file(&job.output);
        bail!("No video frames decoded (check --start offset or input file)");
    }

    let elapsed = started.elapsed();
    if !job.quiet {
        let speed_fps = frames_rendered as f64 / elapsed.as_secs_f64().max(0.001);
        eprintln!(
            "\r[crt-video] Done: {frames_rendered} frames in {:.2}s ({speed_fps:.1} fps) -> {}",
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
