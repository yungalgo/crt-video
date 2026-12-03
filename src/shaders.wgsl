// Fused CRT multi-pass + native YUV420p GPU shader suite.
// Ported from code4fukui/crt-filter (MIT) and Mattias Gustavsson's crtview (MIT/PD).

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> VertexOut {
    var out: VertexOut;
    let x = f32((vid & 1u) << 2u) - 1.0;
    let y = f32((vid & 2u) << 1u) - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

// ============================================================================
// Pass: 5-tap Hardware-Linear Separable Gaussian Blur (exact 9-tap identity)
// ============================================================================

struct BlurUniforms {
    step: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var blur_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_samp: sampler;
@group(0) @binding(2) var<uniform> blur_u: BlurUniforms;

fn blur5(tex: texture_2d<f32>, samp: sampler, uv: vec2<f32>, b: vec2<f32>) -> vec4<f32> {
    var s = textureSample(tex, samp, uv) * 0.2270270270;
    s += textureSample(tex, samp, uv - 1.3846153846 * b) * 0.3162162162;
    s += textureSample(tex, samp, uv + 1.3846153846 * b) * 0.3162162162;
    s += textureSample(tex, samp, uv - 3.2307692308 * b) * 0.0702702703;
    s += textureSample(tex, samp, uv + 3.2307692308 * b) * 0.0702702703;
    return s;
}

@fragment
fn fs_blur(in: VertexOut) -> @location(0) vec4<f32> {
    return blur5(blur_tex, blur_samp, in.uv, blur_u.step);
}

// 1-pass 4-tap bilinear 2D softness blur (exact identity for separable 9-tap with r <= 0.25).
@fragment
fn fs_soft2d(in: VertexOut) -> @location(0) vec4<f32> {
    let d = blur_u.step;
    return 0.25 * (
        textureSample(blur_tex, blur_samp, in.uv + vec2<f32>(-d.x, -d.y))
        + textureSample(blur_tex, blur_samp, in.uv + vec2<f32>( d.x, -d.y))
        + textureSample(blur_tex, blur_samp, in.uv + vec2<f32>(-d.x,  d.y))
        + textureSample(blur_tex, blur_samp, in.uv + vec2<f32>( d.x,  d.y))
    );
}

// ============================================================================
// Fused MRT Pass: YUV420p Unpack + Vertical Prev Blur + Accumulate + Blend
// Replaces 3 separate passes (blur_prev_v, accumulate, blend) + CPU swscale.
// ============================================================================

struct AccumUniforms {
    blur_v: vec2<f32>,
    decay: f32,
    blend: f32,
    color_flags: u32, // bit 0: bt709, bit 1: full_range, bit 2: use_prev_blur
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

struct AccumOut {
    @location(0) next_accum: vec4<f32>,
    @location(1) work: vec4<f32>,
};

@group(0) @binding(0) var y_tex: texture_2d<f32>;
@group(0) @binding(1) var u_tex: texture_2d<f32>;
@group(0) @binding(2) var v_tex: texture_2d<f32>;
@group(0) @binding(3) var prev_tex: texture_2d<f32>;
@group(0) @binding(4) var nearest_samp: sampler;
@group(0) @binding(5) var linear_samp: sampler;
@group(0) @binding(6) var<uniform> acc_u: AccumUniforms;

fn unpack_yuv(uv: vec2<f32>) -> vec3<f32> {
    let y_raw = textureSample(y_tex, nearest_samp, uv).r;
    let u_raw = textureSample(u_tex, linear_samp, uv).r;
    let v_raw = textureSample(v_tex, linear_samp, uv).r;
    let is_full = (acc_u.color_flags & 2u) != 0u;
    let y = select((y_raw * 255.0 - 16.0) / 219.0, y_raw, is_full);
    let u = select((u_raw * 255.0 - 128.0) / 224.0, u_raw - 0.5, is_full);
    let v = select((v_raw * 255.0 - 128.0) / 224.0, v_raw - 0.5, is_full);
    if ((acc_u.color_flags & 1u) != 0u) {
        return clamp(vec3<f32>(y + 1.5748 * v, y - 0.187324 * u - 0.468124 * v, y + 1.8556 * u), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return clamp(vec3<f32>(y + 1.402 * v, y - 0.344136 * u - 0.714136 * v, y + 1.772 * u), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_accum_blend(in: VertexOut) -> AccumOut {
    let src = vec4<f32>(unpack_yuv(in.uv), 1.0);
    if (acc_u.decay == 0.0 && acc_u.blend == 0.0) {
        return AccumOut(src, src);
    }
    var prev: vec4<f32>;
    if ((acc_u.color_flags & 4u) != 0u) {
        prev = blur5(prev_tex, linear_samp, in.uv, acc_u.blur_v);
    } else {
        prev = textureSample(prev_tex, linear_samp, in.uv);
    }
    let next_accum = max(src, prev * acc_u.decay);
    let work = max(src, next_accum * acc_u.blend);
    return AccumOut(next_accum, work);
}

// ============================================================================
// Pass: Final CRT Compositor (96-byte 16-byte-aligned uniform block)
// ============================================================================

struct CrtUniforms {
    resolution: vec2<f32>,
    time: f32,
    curvature: f32,
    bgcolor: vec3<f32>,
    aberration: f32,
    tint: vec3<f32>,
    ghosting: f32,
    scanlines: f32,
    scanline_density: f32,
    scanline_speed: f32,
    shadow_mask: f32,
    vignette: f32,
    noise: f32,
    flicker: f32,
    brightness: f32,
    black_lift: f32,
    scale_ratio: f32,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var crt_backbuffer: texture_2d<f32>;
@group(0) @binding(1) var crt_blurbuffer: texture_2d<f32>;
@group(0) @binding(2) var crt_samp: sampler;
@group(0) @binding(3) var<uniform> crt_u: CrtUniforms;

fn glsl_mod(x: f32, y: f32) -> f32 { return x - y * floor(x / y); }

fn tsample(tex: texture_2d<f32>, tc: vec2<f32>) -> vec3<f32> {
    let raw = textureSample(tex, crt_samp, vec2<f32>(tc.x, 1.0 - tc.y)).rgb;
    return pow(max(abs(raw), vec3<f32>(0.0)), vec3<f32>(2.2)) * crt_u.brightness;
}

fn filmic(lcol: vec3<f32>) -> vec3<f32> {
    let x = max(vec3<f32>(0.0), lcol - vec3<f32>(0.004));
    return (x * (6.2 * x + 0.5)) / (x * (6.2 * x + 1.7) + 0.06);
}

fn curve(uv_in: vec2<f32>) -> vec2<f32> {
    var u = (uv_in - 0.5) * 2.0;
    u *= vec2<f32>(1.049, 1.042);
    u -= vec2<f32>(-0.008, 0.008);
    u.x *= 1.0 + pow(abs(u.y) / 5.0, 2.0);
    u.y *= 1.0 + pow(abs(u.x) / 4.0, 2.0);
    return u * 0.5 + 0.5;
}

fn rand(co: vec2<f32>) -> f32 {
    return fract(sin(glsl_mod(dot(co, vec2<f32>(12.9898, 78.233)), 3.14)) * 43758.5453);
}

@fragment
fn fs_crt(in: VertexOut) -> @location(0) vec4<f32> {
    let uv = vec2<f32>(in.uv.x, 1.0 - in.uv.y);
    let frag_coord = vec2<f32>(in.pos.x, crt_u.resolution.y - in.pos.y);
    let time = crt_u.time;
    let eff_res = crt_u.resolution * crt_u.scale_ratio;
    let curved_uv = mix(uv, curve(uv), crt_u.curvature);

    var x = sin(0.1 * time + curved_uv.y * 13.0)
          * sin(0.23 * time + curved_uv.y * 19.0)
          * sin(0.3 + 0.11 * time + curved_uv.y * 23.0) * 0.0012;
    x += (sin((frag_coord.y * crt_u.scale_ratio) / 1.5) / eff_res.x) * 0.25;
    x *= 0.2 * crt_u.aberration;

    let ab = crt_u.aberration;
    let lift = crt_u.black_lift;
    var col = vec3<f32>(
        tsample(crt_backbuffer, vec2<f32>(x + curved_uv.x + 0.0009 * ab, curved_uv.y + 0.0009 * ab)).x + lift,
        tsample(crt_backbuffer, vec2<f32>(x + curved_uv.x,               curved_uv.y - 0.0011 * ab)).y + lift,
        tsample(crt_backbuffer, vec2<f32>(x + curved_uv.x - 0.0015 * ab, curved_uv.y)).z + lift,
    );

    if (crt_u.ghosting > 0.0) {
        var lum = clamp(col.r * 0.299 + col.g * 0.587 + col.b * 0.114, 0.0, 1.0);
        lum = (lum * lum) * 0.85 + 0.15;
        let ghs = crt_u.ghosting;
        let r = tsample(crt_blurbuffer, vec2<f32>(x - 0.014, -0.027) * 0.85 + 0.007 * vec2<f32>(0.35 * sin(1.0 / 7.0 + 15.0 * curved_uv.y + 0.9 * time), 0.35 * sin(2.0 / 7.0 + 10.0 * curved_uv.y + 1.37 * time)) + vec2<f32>(curved_uv.x + 0.001, curved_uv.y + 0.001)) * vec3<f32>(0.5, 0.25, 0.25);
        let g = tsample(crt_blurbuffer, vec2<f32>(x - 0.019, -0.020) * 0.85 + 0.007 * vec2<f32>(0.35 * cos(1.0 / 9.0 + 15.0 * curved_uv.y + 0.5 * time), 0.35 * sin(2.0 / 9.0 + 10.0 * curved_uv.y + 1.50 * time)) + vec2<f32>(curved_uv.x, curved_uv.y - 0.002)) * vec3<f32>(0.25, 0.5, 0.25);
        let b = tsample(crt_blurbuffer, vec2<f32>(x - 0.017, -0.003) * 0.85 + 0.007 * vec2<f32>(0.35 * sin(2.0 / 3.0 + 15.0 * curved_uv.y + 0.7 * time), 0.35 * cos(2.0 / 3.0 + 10.0 * curved_uv.y + 1.63 * time)) + vec2<f32>(curved_uv.x - 0.002, curved_uv.y)) * vec3<f32>(0.25, 0.25, 0.5);
        let rc = clamp(3.0 * r, vec3<f32>(0.0), vec3<f32>(1.0));
        let gc = clamp(3.0 * g, vec3<f32>(0.0), vec3<f32>(1.0));
        let bc = clamp(3.0 * b, vec3<f32>(0.0), vec3<f32>(1.0));
        col += ((ghs * 0.701) * (rc * rc) + (ghs * 0.413) * (gc * gc) + (ghs * 0.886) * (bc * bc)) * lum;
    }

    col *= crt_u.tint;
    let c2 = col * col;
    col = clamp(1.3 * col + 0.75 * c2 + 1.25 * c2 * c2 * col, vec3<f32>(0.0), vec3<f32>(10.0));

    if (crt_u.vignette > 0.0) {
        var vig = 1.5 * pow(max(0.1 + 16.0 * curved_uv.x * curved_uv.y * (1.0 - curved_uv.x) * (1.0 - curved_uv.y), 0.0), 0.25);
        if (vig > 1.0) { vig = 1.0 + smoothstep(1.0, 1.5, vig) * 0.2; }
        col *= mix(1.0, vig, crt_u.vignette);
    }
    if (crt_u.scanlines > 0.0) {
        let s = pow(clamp(0.35 + 0.18 * sin(crt_u.scanline_speed * time + curved_uv.y * eff_res.y * crt_u.scanline_density), 0.0, 1.0), 0.9);
        col *= mix(1.0, s, crt_u.scanlines);
    }
    if (crt_u.shadow_mask > 0.0) {
        col *= 1.0 - crt_u.shadow_mask * clamp(glsl_mod(frag_coord.x * crt_u.scale_ratio, 3.0) * 0.5, 0.0, 1.0);
    }
    col = filmic(col);
    if (crt_u.noise > 0.0) {
        let seed = curved_uv * eff_res;
        let n = pow(max(vec3<f32>(rand(seed + time), rand(seed + time * 2.0), rand(seed + time * 3.0)), vec3<f32>(0.0)), vec3<f32>(1.5));
        col -= crt_u.noise * n;
    }
    if (crt_u.flicker > 0.0) {
        col *= 1.0 - crt_u.flicker * (sin(50.0 * time + curved_uv.y * 2.0) * 0.5 + 0.5);
    }
    if (curved_uv.x < 0.0 || curved_uv.x > 1.0 || curved_uv.y < 0.0 || curved_uv.y > 1.0) {
        col = crt_u.bgcolor;
    }
    return vec4<f32>(col, 1.0);
}

// ============================================================================
// Compute Pass: Tightly Packed RGBA -> BT.601 Studio-Swing YUV420p (I420)
// Eliminates 256B row padding, cuts readback & pipe bandwidth by 2.67x,
// and eliminates ffmpeg CPU swscale on the encoder.
// ============================================================================

struct PackUniforms {
    width: u32,
    height: u32,
    y_size: u32,
    uv_size: u32,
};

@group(0) @binding(0) var pack_tex: texture_2d<f32>;
@group(0) @binding(1) var pack_samp: sampler;
@group(0) @binding(2) var<storage, read_write> pack_out: array<u32>;
@group(0) @binding(3) var<uniform> pack_u: PackUniforms;

fn pack_byte(idx: u32) -> u32 {
    let w = pack_u.width;
    let h = pack_u.height;
    let y_size = pack_u.y_size;
    let uv_size = pack_u.uv_size;
    if (idx < y_size) {
        let px = idx % w;
        let py = idx / w;
        let c = textureLoad(pack_tex, vec2<i32>(i32(px), i32(py)), 0).rgb;
        return u32(clamp(round(16.0 + 65.481 * c.r + 128.553 * c.g + 24.966 * c.b), 0.0, 255.0));
    }
    let total = y_size + 2u * uv_size;
    if (idx >= total) { return 0u; }
    let cw = w / 2u;
    let is_v = idx >= y_size + uv_size;
    let ci = idx - y_size - select(0u, uv_size, is_v);
    let cx = ci % cw;
    let cy = ci / cw;
    // Exact center of the 2x2 pixel block -> 1 hardware bilinear fetch averages all 4 pixels.
    let uv = vec2<f32>((f32(cx * 2u) + 1.0) / f32(w), (f32(cy * 2u) + 1.0) / f32(h));
    let c = textureSampleLevel(pack_tex, pack_samp, uv, 0.0).rgb;
    if (!is_v) {
        return u32(clamp(round(128.0 - 37.797 * c.r - 74.203 * c.g + 112.0 * c.b), 0.0, 255.0));
    }
    return u32(clamp(round(128.0 + 112.0 * c.r - 93.786 * c.g - 18.214 * c.b), 0.0, 255.0));
}

@compute @workgroup_size(256)
fn cs_pack_yuv420(@builtin(global_invocation_id) gid: vec3<u32>) {
    let base = gid.x * 4u;
    if (base >= pack_u.y_size + 2u * pack_u.uv_size) { return; }
    pack_out[gid.x] = pack_byte(base)
        | (pack_byte(base + 1u) << 8u)
        | (pack_byte(base + 2u) << 16u)
        | (pack_byte(base + 3u) << 24u);
}
