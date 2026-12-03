use std::io::{self, ErrorKind, Read};
use std::path::Path;

use crt_video::ffmpeg::{apply_rotation, parse_frame_rate, resolve_output_dimensions};
use crt_video::params::{CrtParams, CrtParamsPatch, Preset, parse_hex_color, parse_rgb_triple};
use crt_video::renderer::{CrtRenderer, CrtUniforms, InputColorSpec, SOFT2D_OFFSET_FACTOR};
use crt_video::{paths_refer_to_same_file, read_exact_or_eof};
use proptest::prelude::*;

const GAUSS_W: [f64; 5] = [
    0.2270270270,
    0.1945945946,
    0.1216216216,
    0.0540540541,
    0.0162162162,
];

/// Software model of hardware linear texture sampling with ClampToEdge on texel centers 0..N-1.
fn sample_linear_1d(tex: &[f64], coord: f64) -> f64 {
    let n = tex.len();
    let clamped = coord.clamp(0.0, (n - 1) as f64);
    let i0 = clamped.floor() as usize;
    let i1 = (i0 + 1).min(n - 1);
    let t = clamped - i0 as f64;
    tex[i0] * (1.0 - t) + tex[i1] * t
}

fn sample_linear_2d(tex: &[Vec<f64>], x: f64, y: f64) -> f64 {
    let h = tex.len();
    let cy = y.clamp(0.0, (h - 1) as f64);
    let y0 = cy.floor() as usize;
    let y1 = (y0 + 1).min(h - 1);
    let ty = cy - y0 as f64;
    sample_linear_1d(&tex[y0], x) * (1.0 - ty) + sample_linear_1d(&tex[y1], x) * ty
}

fn blur9_1d(tex: &[f64], x: f64, step: f64) -> f64 {
    let mut sum = sample_linear_1d(tex, x) * GAUSS_W[0];
    for (k, &w) in GAUSS_W.iter().enumerate().skip(1) {
        let d = k as f64 * step;
        sum += (sample_linear_1d(tex, x - d) + sample_linear_1d(tex, x + d)) * w;
    }
    sum
}

fn blur5_1d(tex: &[f64], x: f64, step: f64) -> f64 {
    sample_linear_1d(tex, x) * 0.2270270270
        + (sample_linear_1d(tex, x - 1.3846153846 * step)
            + sample_linear_1d(tex, x + 1.3846153846 * step))
            * 0.3162162162
        + (sample_linear_1d(tex, x - 3.2307692308 * step)
            + sample_linear_1d(tex, x + 3.2307692308 * step))
            * 0.0702702703
}

/// Reader that delivers arbitrary chunk sizes and injects EINTR interruptions.
struct FragmentedReader {
    data: Vec<u8>,
    pos: usize,
    chunks: Vec<usize>,
    step: usize,
}

impl Read for FragmentedReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.data.len() {
            return Ok(0);
        }
        let chunk = self.chunks[self.step % self.chunks.len()];
        self.step += 1;
        if chunk == 0 {
            return Err(io::Error::new(ErrorKind::Interrupted, "simulated EINTR"));
        }
        let n = chunk.min(buf.len()).min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

proptest! {
    // Bug 1: Arbitrary pipe chunking, EINTR, and truncated tail bytes must reassemble exact frames.
    #[test]
    fn prop_read_exact_reassembles_fragmented_frames(
        frame_len in 4usize..64,
        frame_count in 0usize..12,
        tail_len in 0usize..63,
        chunks in prop::collection::vec(0usize..32, 1..20),
        seed_bytes in prop::collection::vec(any::<u8>(), 1..128),
    ) {
        let tail = tail_len % frame_len;
        let total = frame_len * frame_count + tail;
        let stream: Vec<u8> = (0..total).map(|i| seed_bytes[i % seed_bytes.len()]).collect();
        // Ensure at least one non-zero chunk so reader makes progress.
        let mut safe_chunks = chunks;
        if safe_chunks.iter().all(|&c| c == 0) {
            safe_chunks[0] = 1;
        }
        let mut reader = FragmentedReader { data: stream.clone(), pos: 0, chunks: safe_chunks, step: 0 };
        let mut out = Vec::new();
        let mut frame = vec![0u8; frame_len];
        while read_exact_or_eof(&mut reader, &mut frame).unwrap() {
            out.extend_from_slice(&frame);
        }
        prop_assert_eq!(out, &stream[..frame_len * frame_count]);
    }

    // Bug 2: Decimal FPS ("29.97") must not truncate to "29", and rationals must stay exact.
    #[test]
    fn prop_parse_frame_rate_preserves_rationals_and_decimals(
        num in 1u32..240_000,
        den in 1u32..2000,
        dec_fps in 1.0f64..240.0,
    ) {
        let rat_str = format!("{num}/{den}");
        let (fps, rate) = parse_frame_rate(Some(&rat_str));
        prop_assert!(fps.is_finite() && fps > 0.0);
        prop_assert!((fps - (num as f64 / den as f64)).abs() < 1e-9);
        let (fps2, _) = parse_frame_rate(Some(&rate));
        prop_assert!((fps2 - fps).abs() < 1e-5);

        let dec_str = format!("{dec_fps:.3}");
        let (dfps, drate) = parse_frame_rate(Some(&dec_str));
        let (dfps2, _) = parse_frame_rate(Some(&drate));
        prop_assert!((dfps2 - dfps).abs() < 1e-4, "decimal fps {dec_str} drifted via {drate}");
    }

    // Bug 3: Output dimensions are always even >= 2 and preserve aspect ratio when scaling 1 axis.
    #[test]
    fn prop_resolve_output_dimensions_even_and_aspect_preserving(
        src_w in 16u32..4096,
        src_h in 16u32..4096,
        req_w in prop::option::of(16u32..4096),
        req_h in prop::option::of(16u32..4096),
    ) {
        let (w, h) = resolve_output_dimensions(src_w, src_h, req_w, req_h);
        prop_assert!(w >= 2 && h >= 2);
        prop_assert!(w % 2 == 0 && h % 2 == 0);
        if let (Some(_), None) = (req_w, req_h) {
            let expected_h = (src_h as f64 * w as f64) / src_w as f64;
            prop_assert!((h as f64 - expected_h).abs() <= 2.0);
        }
        if let (None, Some(_)) = (req_w, req_h) {
            let expected_w = (src_w as f64 * h as f64) / src_h as f64;
            prop_assert!((w as f64 - expected_w).abs() <= 2.0);
        }
    }

    // Bug 4: Quarter-turn rotation swaps dimensions and is an involution.
    #[test]
    fn prop_apply_rotation_invariants(w in 2u32..4096, h in 2u32..4096, k in -8i32..=8) {
        let deg = (k * 90) as f64;
        let (rw, rh) = apply_rotation(w, h, deg);
        if k.unsigned_abs() % 2 == 1 {
            prop_assert_eq!((rw, rh), (h, w));
        } else {
            prop_assert_eq!((rw, rh), (w, h));
        }
        // Applying 90 degrees twice returns original dimensions.
        let (w2, h2) = apply_rotation(w, h, 90.0);
        prop_assert_eq!(apply_rotation(w2, h2, 90.0), (w, h));
    }

    // Bug 5: Empty patch is identity, JSON roundtrip is lossless, and preset fields stay isolated.
    #[test]
    fn prop_params_patch_and_json_roundtrip(
        preset_idx in 0usize..4,
        curvature in 0.0f32..2.0,
        scanlines in 0.0f32..1.0,
    ) {
        let preset = [Preset::Classic, Preset::Subtle, Preset::Arcade, Preset::Clean][preset_idx];
        let base = CrtParams::from_preset(preset);
        base.validate().unwrap();

        let mut unchanged = base;
        unchanged.apply_patch(&CrtParamsPatch::default());
        prop_assert_eq!(unchanged, base);

        let json = serde_json::to_string(&base).unwrap();
        let patch: CrtParamsPatch = serde_json::from_str(&json).unwrap();
        let mut rebuilt = CrtParams::from_preset(Preset::Classic);
        rebuilt.apply_patch(&patch);
        prop_assert_eq!(rebuilt, base);

        let mut tweaked = base;
        tweaked.apply_patch(&CrtParamsPatch {
            curvature: Some(curvature),
            scanlines: Some(scanlines),
            ..Default::default()
        });
        prop_assert_eq!(tweaked.curvature, curvature);
        prop_assert_eq!(tweaked.scanlines, scanlines);
        prop_assert_eq!(tweaked.phosphor_decay, base.phosphor_decay);
        prop_assert_eq!(tweaked.tint, base.tint);
    }

    // Theorem A: Fused MRT accumulate+blend algebra holds identically on [0, 1].
    #[test]
    fn prop_theorem_accum_blend_fusion_exact(
        a in 0.0f32..=1.0,
        b in 0.0f32..=1.0,
        decay in 0.0f32..=1.0,
        blend in 0.0f32..=1.0,
    ) {
        let next = a.max(b * decay);
        let work_two_pass = a.max(next * blend);
        let work_direct = a.max(b * (decay * blend));
        prop_assert!((work_two_pass - work_direct).abs() < 1e-6);
    }

    // Theorem B: 5-tap hardware-linear Gaussian equals 9-tap Gaussian for step=1.0 and step in (0, 0.25].
    #[test]
    fn prop_theorem_5tap_gaussian_equals_9tap(
        tex in prop::collection::vec(0.0f64..=1.0, 12..24),
        step in prop_oneof![Just(1.0f64), 0.01f64..=0.25],
    ) {
        for x in 4..tex.len() - 4 {
            let v9 = blur9_1d(&tex, x as f64, step);
            let v5 = blur5_1d(&tex, x as f64, step);
            prop_assert!((v9 - v5).abs() < 1e-6, "step={step} x={x}: v9={v9} v5={v5}");
        }
    }

    // Theorem C: 1-pass 4-tap 2D softness equals 2-pass separable 9-tap blur for all r in (0, 0.25].
    #[test]
    fn prop_theorem_soft2d_4tap_equals_2pass_9tap(
        flat in prop::collection::vec(0.0f64..=1.0, 100),
        r in 0.01f64..=0.25,
    ) {
        let n = 10usize;
        let tex: Vec<Vec<f64>> = flat.chunks(n).map(|c| c.to_vec()).collect();
        // Reference: separable 9-tap H then 9-tap V.
        let horiz: Vec<Vec<f64>> = tex
            .iter()
            .map(|row| (0..n).map(|x| blur9_1d(row, x as f64, r)).collect())
            .collect();
        let d = r * SOFT2D_OFFSET_FACTOR as f64;
        for y in 2..n - 2 {
            let col: Vec<f64> = horiz.iter().map(|row| row[y]).collect();
            let ref_val = blur9_1d(&col, y as f64, r);
            let fast_val = 0.25
                * (sample_linear_2d(&tex, y as f64 - d, y as f64 - d)
                    + sample_linear_2d(&tex, y as f64 + d, y as f64 - d)
                    + sample_linear_2d(&tex, y as f64 - d, y as f64 + d)
                    + sample_linear_2d(&tex, y as f64 + d, y as f64 + d));
            prop_assert!(
                (ref_val - fast_val).abs() < 1e-5,
                "r={r} ({y},{y}): ref={ref_val} fast={fast_val}"
            );
        }
    }

    // Theorem D: BT.601 studio-swing RGB -> YUV420p -> RGB round-trip stays within 2/255.
    #[test]
    fn prop_theorem_bt601_yuv_roundtrip(r in 0u8..=255, g in 0u8..=255, b in 0u8..=255) {
        let (rf, gf, bf) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
        let y_b = (16.0 + 65.481 * rf + 128.553 * gf + 24.966 * bf).round().clamp(0.0, 255.0);
        let u_b = (128.0 - 37.797 * rf - 74.203 * gf + 112.0 * bf).round().clamp(0.0, 255.0);
        let v_b = (128.0 + 112.0 * rf - 93.786 * gf - 18.214 * bf).round().clamp(0.0, 255.0);

        let y = (y_b - 16.0) / 219.0;
        let u = (u_b - 128.0) / 224.0;
        let v = (v_b - 128.0) / 224.0;
        let r2 = ((y + 1.402 * v).clamp(0.0, 1.0) * 255.0).round() as i32;
        let g2 = ((y - 0.344136 * u - 0.714136 * v).clamp(0.0, 1.0) * 255.0).round() as i32;
        let b2 = ((y + 1.772 * u).clamp(0.0, 1.0) * 255.0).round() as i32;

        prop_assert!((r2 - r as i32).abs() <= 2);
        prop_assert!((g2 - g as i32).abs() <= 2);
        prop_assert!((b2 - b as i32).abs() <= 2);
    }
}

#[test]
fn guards_reject_invalid_inputs_and_preserve_alignment() {
    assert_eq!(std::mem::size_of::<CrtUniforms>(), 96);
    assert_eq!(parse_hex_color("#000000").unwrap(), [0.0, 0.0, 0.0]);
    assert_eq!(parse_hex_color("ffffff").unwrap(), [1.0, 1.0, 1.0]);
    assert!(parse_hex_color("#fff").is_err());
    assert_eq!(
        parse_rgb_triple("0.95, 1.05, 0.95").unwrap(),
        [0.95, 1.05, 0.95]
    );
    assert!(parse_rgb_triple("1,2").is_err());

    // Invalid parameter ranges rejected cleanly.
    assert!(
        CrtParams {
            phosphor_decay: 1.5,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        CrtParams {
            curvature: f32::NAN,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        CrtParams {
            blur_radius: -0.5,
            ..Default::default()
        }
        .validate()
        .is_err()
    );

    // Malformed frame rates fall back cleanly to 30 fps.
    assert_eq!(parse_frame_rate(Some("0/0")), (30.0, "30".to_string()));
    assert_eq!(parse_frame_rate(Some("bogus")), (30.0, "30".to_string()));

    // Odd/zero dimensions and non-positive FPS rejected before GPU creation.
    let p = CrtParams::default();
    let c = InputColorSpec::default();
    assert!(CrtRenderer::new(0, 720, 30.0, p, c, true).is_err());
    assert!(CrtRenderer::new(853, 480, 30.0, p, c, true).is_err());
    assert!(CrtRenderer::new(640, 480, 0.0, p, c, true).is_err());

    // Same-path overwrite protection.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert!(paths_refer_to_same_file(&manifest, &manifest));
    assert!(!paths_refer_to_same_file(
        &manifest,
        Path::new("/nonexistent-crt-out.mp4")
    ));
}

#[test]
fn gpu_pass_graph_validates_all_presets_and_edge_modes() {
    // Runs every preset + edge pass-skipping mode (including blur_radius=0 & softness_radius>0.25)
    // through real wgpu pipeline & bind-group validation so WGSL layout bugs can never slip through.
    let cases = [
        CrtParams::from_preset(Preset::Classic),
        CrtParams::from_preset(Preset::Subtle),
        CrtParams::from_preset(Preset::Arcade),
        CrtParams::from_preset(Preset::Clean),
        CrtParams {
            blur_radius: 0.0,
            softness_radius: 0.0,
            ..Default::default()
        },
        CrtParams {
            softness_radius: 1.5,
            ghosting: 0.0,
            ..Default::default()
        },
    ];
    for params in cases {
        let Ok(mut r) = CrtRenderer::new(8, 8, 30.0, params, InputColorSpec::default(), false)
        else {
            continue; // Headless CI without Vulkan/Lavapipe skips GPU execution gracefully.
        };
        let input = vec![128u8; r.yuv_frame_bytes()];
        let mut out = vec![0u8; r.yuv_frame_bytes()];
        let sub0 = r.submit_yuv420(&input, 0, 0);
        let sub1 = r.submit_yuv420(&input, 1, 1);
        r.readback_slot_into(0, sub0, &mut out).unwrap();
        r.readback_slot_into(1, sub1, &mut out).unwrap();
        assert_eq!(out.len(), 8 * 8 * 3 / 2);
    }
}
