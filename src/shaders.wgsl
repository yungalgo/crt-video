// CRT multi-pass shader suite ported to WGSL from code4fukui/crt-filter (MIT)
// and Mattias Gustavsson's crtview (MIT / Public Domain).
//
// Coordinate convention:
// - wgpu textures & render targets use top-left origin: uv=(0,0) at top-left,
//   matching ffmpeg's top-down rawvideo RGBA layout with zero CPU row flipping.
// - Inside `fs_crt`, `uv` and `frag_coord` are mapped to exact WebGL bottom-left
//   coordinates so curvature offset, RGB shift directions, ghosting drift,
//   scanline scroll, and noise seed match the legacy WebGL1 renderer bit-for-bit.

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> VertexOut {
    // Oversized single triangle covering clip space [-1, 1] x [-1, 1].
    var out: VertexOut;
    let x = f32((vid & 1u) << 2u) - 1.0;
    let y = f32((vid & 2u) << 1u) - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

// ============================================================================
// Pass: Separable 5-tap Hardware-Linear Gaussian Blur
//
// Mathematically identical to the classic 9-tap Gaussian (w0=0.2270270270,
// w1=0.1945945946, w2=0.1216216216, w3=0.0540540541, w4=0.0162162162) when
// sampled through a linear sampler, reducing texture fetches by 44%.
// ============================================================================

struct BlurUniforms {
    blur: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var blur_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_samp: sampler;
@group(0) @binding(2) var<uniform> blur_u: BlurUniforms;

@fragment
fn fs_blur(in: VertexOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let b = blur_u.blur;
    var sum = textureSample(blur_tex, blur_samp, uv) * 0.2270270270;
    sum += textureSample(blur_tex, blur_samp, uv - 1.3846153846 * b) * 0.3162162162;
    sum += textureSample(blur_tex, blur_samp, uv + 1.3846153846 * b) * 0.3162162162;
    sum += textureSample(blur_tex, blur_samp, uv - 3.2307692308 * b) * 0.0702702703;
    sum += textureSample(blur_tex, blur_samp, uv + 3.2307692308 * b) * 0.0702702703;
    return sum;
}

// ============================================================================
// Pass: Max-Mix (handles both `accumulate` and `blend`)
// ============================================================================

struct MixUniforms {
    modulate: f32,
    factor: f32,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var mix_tex0: texture_2d<f32>;
@group(0) @binding(1) var mix_samp0: sampler;
@group(0) @binding(2) var mix_tex1: texture_2d<f32>;
@group(0) @binding(3) var mix_samp1: sampler;
@group(0) @binding(4) var<uniform> mix_u: MixUniforms;

@fragment
fn fs_max_mix(in: VertexOut) -> @location(0) vec4<f32> {
    let a = textureSample(mix_tex0, mix_samp0, in.uv) * mix_u.modulate;
    let b = textureSample(mix_tex1, mix_samp1, in.uv);
    return max(a, b * mix_u.factor);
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

fn glsl_mod(x: f32, y: f32) -> f32 {
    return x - y * floor(x / y);
}

fn tsample(tex: texture_2d<f32>, tc: vec2<f32>) -> vec3<f32> {
    let raw = textureSample(tex, crt_samp, vec2<f32>(tc.x, 1.0 - tc.y)).rgb;
    let s = pow(max(abs(raw), vec3<f32>(0.0)), vec3<f32>(2.2));
    return s * crt_u.brightness;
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
    let a = 12.9898;
    let b = 78.233;
    let c = 43758.5453;
    let dt = dot(co, vec2<f32>(a, b));
    let sn = glsl_mod(dt, 3.14);
    return fract(sin(sn) * c);
}

@fragment
fn fs_crt(in: VertexOut) -> @location(0) vec4<f32> {
    // Map wgpu top-left coordinates to exact WebGL bottom-left convention.
    let uv = vec2<f32>(in.uv.x, 1.0 - in.uv.y);
    let frag_coord = vec2<f32>(in.pos.x, crt_u.resolution.y - in.pos.y);
    let time = crt_u.time;
    let res = crt_u.resolution;
    let eff_res = res * crt_u.scale_ratio;

    // Barrel curvature (classic: curvature = 0.6 -> mix(curve(uv), uv, 0.4))
    let curved_uv = mix(uv, curve(uv), crt_u.curvature);
    let scuv = curved_uv;

    // Main color + subtle horizontal wobble + RGB convergence offsets
    var x = sin(0.1 * time + curved_uv.y * 13.0)
          * sin(0.23 * time + curved_uv.y * 19.0)
          * sin(0.3 + 0.11 * time + curved_uv.y * 23.0)
          * 0.0012;
    let o = sin((frag_coord.y * crt_u.scale_ratio) / 1.5) / eff_res.x;
    x += o * 0.25;
    x *= 0.2 * crt_u.aberration;

    let ab = crt_u.aberration;
    let lift = crt_u.black_lift;
    var col: vec3<f32>;
    col.r = tsample(crt_backbuffer, vec2<f32>(x + scuv.x + 0.0009 * ab, scuv.y + 0.0009 * ab)).x + lift;
    col.g = tsample(crt_backbuffer, vec2<f32>(x + scuv.x + 0.0000,      scuv.y - 0.0011 * ab)).y + lift;
    col.b = tsample(crt_backbuffer, vec2<f32>(x + scuv.x - 0.0015 * ab, scuv.y + 0.0000)).z + lift;

    // Drifting RGB ghosting / halation (uniform branch skips 3 texture taps when ghosting == 0)
    if (crt_u.ghosting > 0.0) {
        var lum = clamp(col.r * 0.299 + col.g * 0.587 + col.b * 0.114, 0.0, 1.0);
        lum = 1.0 - lum * lum;
        lum = (1.0 - lum) * 0.85 + 0.15;

        let ghs = crt_u.ghosting;
        let r = tsample(
            crt_blurbuffer,
            vec2<f32>(x - 0.014, -0.027) * 0.85
                + 0.007 * vec2<f32>(
                    0.35 * sin(1.0 / 7.0 + 15.0 * curved_uv.y + 0.9 * time),
                    0.35 * sin(2.0 / 7.0 + 10.0 * curved_uv.y + 1.37 * time),
                )
                + vec2<f32>(scuv.x + 0.001, scuv.y + 0.001),
        ) * vec3<f32>(0.5, 0.25, 0.25);

        let g = tsample(
            crt_blurbuffer,
            vec2<f32>(x - 0.019, -0.020) * 0.85
                + 0.007 * vec2<f32>(
                    0.35 * cos(1.0 / 9.0 + 15.0 * curved_uv.y + 0.5 * time),
                    0.35 * sin(2.0 / 9.0 + 10.0 * curved_uv.y + 1.50 * time),
                )
                + vec2<f32>(scuv.x + 0.000, scuv.y - 0.002),
        ) * vec3<f32>(0.25, 0.5, 0.25);

        let b = tsample(
            crt_blurbuffer,
            vec2<f32>(x - 0.017, -0.003) * 0.85
                + 0.007 * vec2<f32>(
                    0.35 * sin(2.0 / 3.0 + 15.0 * curved_uv.y + 0.7 * time),
                    0.35 * cos(2.0 / 3.0 + 10.0 * curved_uv.y + 1.63 * time),
                )
                + vec2<f32>(scuv.x - 0.002, scuv.y + 0.000),
        ) * vec3<f32>(0.25, 0.25, 0.5);

        let r_c = clamp(3.0 * r, vec3<f32>(0.0), vec3<f32>(1.0));
        let g_c = clamp(3.0 * g, vec3<f32>(0.0), vec3<f32>(1.0));
        let b_c = clamp(3.0 * b, vec3<f32>(0.0), vec3<f32>(1.0));
        var ghost = vec3<f32>(0.0);
        ghost += (ghs * (1.0 - 0.299)) * (r_c * r_c) * lum;
        ghost += (ghs * (1.0 - 0.587)) * (g_c * g_c) * lum;
        ghost += (ghs * (1.0 - 0.114)) * (b_c * b_c) * lum;
        col += ghost;
    }

    // Level adjustment (analog phosphor tint + S-curve)
    col *= crt_u.tint;
    let col2 = col * col;
    let col5 = col2 * col2 * col;
    col = clamp(1.3 * col + 0.75 * col2 + 1.25 * col5, vec3<f32>(0.0), vec3<f32>(10.0));

    // Vignette
    if (crt_u.vignette > 0.0) {
        var vig = 0.1 + 16.0 * curved_uv.x * curved_uv.y * (1.0 - curved_uv.x) * (1.0 - curved_uv.y);
        vig = 1.5 * pow(max(vig, 0.0), 0.25);
        if (vig > 1.0) {
            vig = 1.0 + smoothstep(1.0, 1.5, vig) * 0.2;
        }
        col *= mix(1.0, vig, crt_u.vignette);
    }

    // Scanlines
    if (crt_u.scanlines > 0.0) {
        let scans = clamp(
            0.35 + 0.18 * sin(crt_u.scanline_speed * time + curved_uv.y * eff_res.y * crt_u.scanline_density),
            0.0,
            1.0,
        );
        let s = pow(scans, 0.9);
        col *= mix(1.0, s, crt_u.scanlines);
    }

    // Vertical RGB shadow mask
    if (crt_u.shadow_mask > 0.0) {
        let mask = 1.0 - crt_u.shadow_mask * clamp(glsl_mod(frag_coord.x * crt_u.scale_ratio, 3.0) * 0.5, 0.0, 1.0);
        col *= mask;
    }

    // Filmic tone map
    col = filmic(col);

    // RF noise
    if (crt_u.noise > 0.0) {
        let seed = curved_uv * eff_res;
        let noise_vec = pow(
            max(
                vec3<f32>(
                    rand(seed + time),
                    rand(seed + time * 2.0),
                    rand(seed + time * 3.0),
                ),
                vec3<f32>(0.0),
            ),
            vec3<f32>(1.5),
        );
        col -= crt_u.noise * noise_vec;
    }

    // Subtle brightness flicker
    if (crt_u.flicker > 0.0) {
        col *= 1.0 - crt_u.flicker * (sin(50.0 * time + curved_uv.y * 2.0) * 0.5 + 0.5);
    }

    // Outer curved bezel clamp
    if (curved_uv.x < 0.0 || curved_uv.x > 1.0 || curved_uv.y < 0.0 || curved_uv.y > 1.0) {
        col = crt_u.bgcolor;
    }

    return vec4<f32>(col, 1.0);
}
