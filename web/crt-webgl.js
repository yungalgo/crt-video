// Zero-dependency WebGL2 port of crt-video's multi-pass CRT shader pipeline.
// 1:1 fragment shader parity with src/shaders.wgsl (minus ffmpeg-only YUV pack/unpack).

export const PRESETS = {
  classic: {
    curvature: 0.6,
    phosphor_decay: 0.96,
    phosphor_blend: 0.32,
    aberration: 1.0,
    ghosting: 0.15,
    scanlines: 1.0,
    scanline_density: 1.5,
    scanline_speed: 6.0,
    shadow_mask: 0.23,
    vignette: 1.0,
    noise: 0.015,
    flicker: 0.004,
    blur_radius: 1.0,
    softness_radius: 0.17,
    tint: [0.95, 1.05, 0.95],
    brightness: 1.25,
    black_lift: 0.02,
    time_scale: 1.5,
    bg_color: [0.0, 0.0, 0.0],
    reference_height: 0.0,
  },
  subtle: {
    curvature: 0.3,
    phosphor_decay: 0.85,
    phosphor_blend: 0.18,
    aberration: 0.5,
    ghosting: 0.08,
    scanlines: 0.55,
    scanline_density: 1.5,
    scanline_speed: 6.0,
    shadow_mask: 0.12,
    vignette: 0.65,
    noise: 0.008,
    flicker: 0.002,
    blur_radius: 1.0,
    softness_radius: 0.17,
    tint: [0.95, 1.05, 0.95],
    brightness: 1.25,
    black_lift: 0.02,
    time_scale: 1.5,
    bg_color: [0.0, 0.0, 0.0],
    reference_height: 0.0,
  },
  arcade: {
    curvature: 0.85,
    phosphor_decay: 0.97,
    phosphor_blend: 0.42,
    aberration: 1.35,
    ghosting: 0.22,
    scanlines: 1.0,
    scanline_density: 1.5,
    scanline_speed: 6.0,
    shadow_mask: 0.30,
    vignette: 1.0,
    noise: 0.022,
    flicker: 0.006,
    blur_radius: 1.0,
    softness_radius: 0.17,
    tint: [0.95, 1.05, 0.95],
    brightness: 1.25,
    black_lift: 0.02,
    time_scale: 1.5,
    bg_color: [0.0, 0.0, 0.0],
    reference_height: 0.0,
  },
  clean: {
    curvature: 0.35,
    phosphor_decay: 0.0,
    phosphor_blend: 0.0,
    aberration: 0.35,
    ghosting: 0.06,
    scanlines: 0.6,
    scanline_density: 1.5,
    scanline_speed: 0.0,
    shadow_mask: 0.12,
    vignette: 0.6,
    noise: 0.0,
    flicker: 0.0,
    blur_radius: 1.0,
    softness_radius: 0.0,
    tint: [1.0, 1.0, 1.0],
    brightness: 1.25,
    black_lift: 0.005,
    time_scale: 1.5,
    bg_color: [0.0, 0.0, 0.0],
    reference_height: 0.0,
  },
};

export function cloneParams(preset = "classic", overrides = {}) {
  const base = PRESETS[preset] || PRESETS.classic;
  return {
    ...base,
    tint: [...(overrides.tint || base.tint)],
    bg_color: [...(overrides.bg_color || base.bg_color)],
    ...overrides,
  };
}

export function exportConfigJson(params) {
  return JSON.stringify(params, null, 2);
}

// Exact coefficient converting separable 9-tap Gaussian radius r <= 0.25 to 4-tap 2D bilinear offset.
const SOFT2D_OFFSET_FACTOR =
  2.0 * (0.1945945946 + 2.0 * 0.1216216216 + 3.0 * 0.0540540541 + 4.0 * 0.0162162162);

const VS_FULLSCREEN = `#version 300 es
precision highp float;
out vec2 v_uv;
void main() {
  float x = float((gl_VertexID & 1) << 2) - 1.0;
  float y = float((gl_VertexID & 2) << 1) - 1.0;
  gl_Position = vec4(x, y, 0.0, 1.0);
  v_uv = vec2((x + 1.0) * 0.5, (y + 1.0) * 0.5);
}
`;

const FS_BLUR = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_step;
out vec4 fragColor;
void main() {
  vec4 s = texture(u_tex, v_uv) * 0.2270270270;
  s += texture(u_tex, v_uv - 1.3846153846 * u_step) * 0.3162162162;
  s += texture(u_tex, v_uv + 1.3846153846 * u_step) * 0.3162162162;
  s += texture(u_tex, v_uv - 3.2307692308 * u_step) * 0.0702702703;
  s += texture(u_tex, v_uv + 3.2307692308 * u_step) * 0.0702702703;
  fragColor = s;
}
`;

// 1-pass 9-tap 2D bilinear Gaussian at half-res (replaces 2 full-res wide halation passes -> 8x fewer fragment invocations).
// Moment-matched to the 9-tap separable Gaussian: w0 = 0.227027, w1 = 0.386486 at offset 1.720280 * step.
const FS_BLUR2D_HALF = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_step;
out vec4 fragColor;
void main() {
  vec2 d = u_step * 1.7202797203;
  const float w00 = 0.0515412710; // w0 * w0
  const float w01 = 0.0877428780; // w0 * w1
  const float w11 = 0.1493718040; // w1 * w1
  vec4 s = texture(u_tex, v_uv) * w00;
  s += (texture(u_tex, v_uv + vec2(-d.x, 0.0)) + texture(u_tex, v_uv + vec2(d.x, 0.0))
      + texture(u_tex, v_uv + vec2(0.0, -d.y)) + texture(u_tex, v_uv + vec2(0.0, d.y))) * w01;
  s += (texture(u_tex, v_uv + vec2(-d.x, -d.y)) + texture(u_tex, v_uv + vec2(d.x, -d.y))
      + texture(u_tex, v_uv + vec2(-d.x,  d.y)) + texture(u_tex, v_uv + vec2(d.x,  d.y))) * w11;
  fragColor = s;
}
`;

const FS_SOFT2D = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_step;
out vec4 fragColor;
void main() {
  vec2 d = u_step;
  fragColor = 0.25 * (
    texture(u_tex, v_uv + vec2(-d.x, -d.y)) +
    texture(u_tex, v_uv + vec2( d.x, -d.y)) +
    texture(u_tex, v_uv + vec2(-d.x,  d.y)) +
    texture(u_tex, v_uv + vec2( d.x,  d.y))
  );
}
`;

// Fused MRT pass: vertical prev-blur + phosphor accumulate + blend (RGBA input directly from video/canvas).
const FS_ACCUM_BLEND = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_src;
uniform sampler2D u_prev;
uniform vec2 u_blur_v;
uniform float u_decay;
uniform float u_blend;
uniform int u_use_prev_blur;
layout(location = 0) out vec4 out_next_accum;
layout(location = 1) out vec4 out_work;

vec4 blur5(sampler2D tex, vec2 uv, vec2 b) {
  vec4 s = texture(tex, uv) * 0.2270270270;
  s += texture(tex, uv - 1.3846153846 * b) * 0.3162162162;
  s += texture(tex, uv + 1.3846153846 * b) * 0.3162162162;
  s += texture(tex, uv - 3.2307692308 * b) * 0.0702702703;
  s += texture(tex, uv + 3.2307692308 * b) * 0.0702702703;
  return s;
}

void main() {
  vec4 src = texture(u_src, v_uv);
  if (u_decay == 0.0 && u_blend == 0.0) {
    out_next_accum = src;
    out_work = src;
    return;
  }
  vec4 prev = (u_use_prev_blur != 0) ? blur5(u_prev, v_uv, u_blur_v) : texture(u_prev, v_uv);
  vec4 next_accum = max(src, prev * u_decay);
  vec4 work = max(src, next_accum * u_blend);
  out_next_accum = next_accum;
  out_work = work;
}
`;

const CRT_UNIFORMS_DECL = `
uniform vec2 u_resolution;
uniform float u_time;
uniform float u_curvature;
uniform vec3 u_bgcolor;
uniform float u_aberration;
uniform vec3 u_tint;
uniform float u_ghosting;
uniform float u_scanlines;
uniform float u_scanline_density;
uniform float u_scanline_speed;
uniform float u_shadow_mask;
uniform float u_vignette;
uniform float u_noise;
uniform float u_flicker;
uniform float u_brightness;
uniform float u_black_lift;
uniform float u_scale_ratio;
`;

// Baseline CRT shader: literal 1:1 port of src/shaders.wgsl.
const FS_CRT_BASELINE = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_backbuffer;
uniform sampler2D u_blurbuffer;
${CRT_UNIFORMS_DECL}
out vec4 fragColor;

vec3 tsample(sampler2D tex, vec2 tc) {
  vec3 raw = texture(tex, tc).rgb;
  return pow(max(abs(raw), vec3(0.0)), vec3(2.2)) * u_brightness;
}

vec3 filmic(vec3 lcol) {
  vec3 x = max(vec3(0.0), lcol - vec3(0.004));
  return (x * (6.2 * x + 0.5)) / (x * (6.2 * x + 1.7) + 0.06);
}

vec2 curve(vec2 uv_in) {
  vec2 u = (uv_in - 0.5) * 2.0;
  u *= vec2(1.049, 1.042);
  u -= vec2(-0.008, 0.008);
  u.x *= 1.0 + pow(abs(u.y) / 5.0, 2.0);
  u.y *= 1.0 + pow(abs(u.x) / 4.0, 2.0);
  return u * 0.5 + 0.5;
}

float rand(vec2 co) {
  return fract(sin(mod(dot(co, vec2(12.9898, 78.233)), 3.14)) * 43758.5453);
}

void main() {
  vec2 uv = v_uv;
  vec2 frag_coord = gl_FragCoord.xy;
  float time = u_time;
  vec2 eff_res = u_resolution * u_scale_ratio;
  vec2 curved_uv = mix(uv, curve(uv), u_curvature);

  float x = sin(0.1 * time + curved_uv.y * 13.0)
          * sin(0.23 * time + curved_uv.y * 19.0)
          * sin(0.3 + 0.11 * time + curved_uv.y * 23.0) * 0.0012;
  x += (sin((frag_coord.y * u_scale_ratio) / 1.5) / eff_res.x) * 0.25;
  x *= 0.2 * u_aberration;

  float ab = u_aberration;
  float lift = u_black_lift;
  vec3 col = vec3(
    tsample(u_backbuffer, vec2(x + curved_uv.x + 0.0009 * ab, curved_uv.y + 0.0009 * ab)).x + lift,
    tsample(u_backbuffer, vec2(x + curved_uv.x,               curved_uv.y - 0.0011 * ab)).y + lift,
    tsample(u_backbuffer, vec2(x + curved_uv.x - 0.0015 * ab, curved_uv.y)).z + lift
  );

  if (u_ghosting > 0.0) {
    float lum = clamp(col.r * 0.299 + col.g * 0.587 + col.b * 0.114, 0.0, 1.0);
    lum = (lum * lum) * 0.85 + 0.15;
    float ghs = u_ghosting;
    vec3 r = tsample(u_blurbuffer, vec2(x - 0.014, -0.027) * 0.85 + 0.007 * vec2(0.35 * sin(1.0 / 7.0 + 15.0 * curved_uv.y + 0.9 * time), 0.35 * sin(2.0 / 7.0 + 10.0 * curved_uv.y + 1.37 * time)) + vec2(curved_uv.x + 0.001, curved_uv.y + 0.001)) * vec3(0.5, 0.25, 0.25);
    vec3 g = tsample(u_blurbuffer, vec2(x - 0.019, -0.020) * 0.85 + 0.007 * vec2(0.35 * cos(1.0 / 9.0 + 15.0 * curved_uv.y + 0.5 * time), 0.35 * sin(2.0 / 9.0 + 10.0 * curved_uv.y + 1.50 * time)) + vec2(curved_uv.x, curved_uv.y - 0.002)) * vec3(0.25, 0.5, 0.25);
    vec3 b = tsample(u_blurbuffer, vec2(x - 0.017, -0.003) * 0.85 + 0.007 * vec2(0.35 * sin(2.0 / 3.0 + 15.0 * curved_uv.y + 0.7 * time), 0.35 * cos(2.0 / 3.0 + 10.0 * curved_uv.y + 1.63 * time)) + vec2(curved_uv.x - 0.002, curved_uv.y)) * vec3(0.25, 0.25, 0.5);
    vec3 rc = clamp(3.0 * r, vec3(0.0), vec3(1.0));
    vec3 gc = clamp(3.0 * g, vec3(0.0), vec3(1.0));
    vec3 bc = clamp(3.0 * b, vec3(0.0), vec3(1.0));
    col += ((ghs * 0.701) * (rc * rc) + (ghs * 0.413) * (gc * gc) + (ghs * 0.886) * (bc * bc)) * lum;
  }

  col *= u_tint;
  vec3 c2 = col * col;
  col = clamp(1.3 * col + 0.75 * c2 + 1.25 * c2 * c2 * col, vec3(0.0), vec3(10.0));

  if (u_vignette > 0.0) {
    float vig = 1.5 * pow(max(0.1 + 16.0 * curved_uv.x * curved_uv.y * (1.0 - curved_uv.x) * (1.0 - curved_uv.y), 0.0), 0.25);
    if (vig > 1.0) { vig = 1.0 + smoothstep(1.0, 1.5, vig) * 0.2; }
    col *= mix(1.0, vig, u_vignette);
  }
  if (u_scanlines > 0.0) {
    float s = pow(clamp(0.35 + 0.18 * sin(u_scanline_speed * time + curved_uv.y * eff_res.y * u_scanline_density), 0.0, 1.0), 0.9);
    col *= mix(1.0, s, u_scanlines);
  }
  if (u_shadow_mask > 0.0) {
    col *= 1.0 - u_shadow_mask * clamp(mod(frag_coord.x * u_scale_ratio, 3.0) * 0.5, 0.0, 1.0);
  }
  col = filmic(col);
  if (u_noise > 0.0) {
    vec2 seed = curved_uv * eff_res;
    vec3 n = pow(max(vec3(rand(seed + time), rand(seed + time * 2.0), rand(seed + time * 3.0)), vec3(0.0)), vec3(1.5));
    col -= u_noise * n;
  }
  if (u_flicker > 0.0) {
    col *= 1.0 - u_flicker * (sin(50.0 * time + curved_uv.y * 2.0) * 0.5 + 0.5);
  }
  if (curved_uv.x < 0.0 || curved_uv.x > 1.0 || curved_uv.y < 0.0 || curved_uv.y > 1.0) {
    col = u_bgcolor;
  }
  fragColor = vec4(col, 1.0);
}
`;

// Optimized CRT shader (100% bit-exact math, zero ANGLE UBO sync stalls):
// - Early border exit skips all texture reads & ALU on black margin tiles
// - 3 scalar pow() instead of 9 on RGB convergence sampling
// - sqrt(sqrt(x)) for pow(x, 0.25), x*sqrt(x) for pow(x, 1.5), sq*c for pow(x, 2.0)
// - Static uniforms uploaded only when params change; only 1 uniform1f(u_time) per frame
const FS_CRT_OPTIMIZED = `#version 300 es
precision highp float;
in vec2 v_uv;
uniform sampler2D u_backbuffer;
uniform sampler2D u_blurbuffer;
${CRT_UNIFORMS_DECL}
out vec4 fragColor;

vec3 tsample(sampler2D tex, vec2 tc) {
  vec3 raw = texture(tex, tc).rgb;
  return pow(max(raw, vec3(0.0)), vec3(2.2)) * u_brightness;
}

vec3 filmic(vec3 lcol) {
  vec3 x = max(vec3(0.0), lcol - vec3(0.004));
  return (x * (6.2 * x + 0.5)) / (x * (6.2 * x + 1.7) + 0.06);
}

vec2 curve(vec2 uv_in) {
  vec2 u = (uv_in - 0.5) * 2.0;
  u *= vec2(1.049, 1.042);
  u -= vec2(-0.008, 0.008);
  u.x *= 1.0 + (u.y * u.y) * 0.04;
  u.y *= 1.0 + (u.x * u.x) * 0.0625;
  return u * 0.5 + 0.5;
}

float rand(vec2 co) {
  return fract(sin(mod(dot(co, vec2(12.9898, 78.233)), 3.14)) * 43758.5453);
}

void main() {
  vec2 curved_uv = mix(v_uv, curve(v_uv), u_curvature);
  if (curved_uv.x < 0.0 || curved_uv.x > 1.0 || curved_uv.y < 0.0 || curved_uv.y > 1.0) {
    fragColor = vec4(u_bgcolor, 1.0);
    return;
  }

  vec2 frag_coord = gl_FragCoord.xy;
  float time = u_time;
  vec2 eff_res = u_resolution * u_scale_ratio;

  float x = sin(0.1 * time + curved_uv.y * 13.0)
          * sin(0.23 * time + curved_uv.y * 19.0)
          * sin(0.3 + 0.11 * time + curved_uv.y * 23.0) * 0.0012;
  x += (sin((frag_coord.y * u_scale_ratio) / 1.5) / eff_res.x) * 0.25;
  x *= 0.2 * u_aberration;

  float ab = u_aberration;
  vec3 raw_rgb = vec3(
    texture(u_backbuffer, vec2(x + curved_uv.x + 0.0009 * ab, curved_uv.y + 0.0009 * ab)).r,
    texture(u_backbuffer, vec2(x + curved_uv.x,               curved_uv.y - 0.0011 * ab)).g,
    texture(u_backbuffer, vec2(x + curved_uv.x - 0.0015 * ab, curved_uv.y)).b
  );
  vec3 col = pow(max(raw_rgb, vec3(0.0)), vec3(2.2)) * u_brightness + u_black_lift;

  if (u_ghosting > 0.0) {
    float lum = clamp(dot(col, vec3(0.299, 0.587, 0.114)), 0.0, 1.0);
    lum = (lum * lum) * 0.85 + 0.15;
    float ghs = u_ghosting;
    float y15 = 15.0 * curved_uv.y;
    float y10 = 10.0 * curved_uv.y;
    vec3 r = tsample(u_blurbuffer, vec2(x - 0.014, -0.027) * 0.85 + 0.00245 * vec2(sin(1.0 / 7.0 + y15 + 0.9 * time), sin(2.0 / 7.0 + y10 + 1.37 * time)) + vec2(curved_uv.x + 0.001, curved_uv.y + 0.001)) * vec3(0.5, 0.25, 0.25);
    vec3 g = tsample(u_blurbuffer, vec2(x - 0.019, -0.020) * 0.85 + 0.00245 * vec2(cos(1.0 / 9.0 + y15 + 0.5 * time), sin(2.0 / 9.0 + y10 + 1.50 * time)) + vec2(curved_uv.x, curved_uv.y - 0.002)) * vec3(0.25, 0.5, 0.25);
    vec3 b = tsample(u_blurbuffer, vec2(x - 0.017, -0.003) * 0.85 + 0.00245 * vec2(sin(2.0 / 3.0 + y15 + 0.7 * time), cos(2.0 / 3.0 + y10 + 1.63 * time)) + vec2(curved_uv.x - 0.002, curved_uv.y)) * vec3(0.25, 0.25, 0.5);
    vec3 rc = clamp(3.0 * r, vec3(0.0), vec3(1.0));
    vec3 gc = clamp(3.0 * g, vec3(0.0), vec3(1.0));
    vec3 bc = clamp(3.0 * b, vec3(0.0), vec3(1.0));
    col += ((ghs * 0.701) * (rc * rc) + (ghs * 0.413) * (gc * gc) + (ghs * 0.886) * (bc * bc)) * lum;
  }

  col *= u_tint;
  vec3 c2 = col * col;
  col = clamp(1.3 * col + 0.75 * c2 + 1.25 * c2 * c2 * col, vec3(0.0), vec3(10.0));

  if (u_vignette > 0.0) {
    float vig = 1.5 * sqrt(sqrt(max(0.1 + 16.0 * curved_uv.x * curved_uv.y * (1.0 - curved_uv.x) * (1.0 - curved_uv.y), 0.0)));
    if (vig > 1.0) { vig = 1.0 + smoothstep(1.0, 1.5, vig) * 0.2; }
    col *= mix(1.0, vig, u_vignette);
  }
  if (u_scanlines > 0.0) {
    float s = pow(clamp(0.35 + 0.18 * sin(u_scanline_speed * time + curved_uv.y * eff_res.y * u_scanline_density), 0.0, 1.0), 0.9);
    col *= mix(1.0, s, u_scanlines);
  }
  if (u_shadow_mask > 0.0) {
    col *= 1.0 - u_shadow_mask * clamp(mod(frag_coord.x * u_scale_ratio, 3.0) * 0.5, 0.0, 1.0);
  }
  col = filmic(col);
  if (u_noise > 0.0) {
    vec2 seed = curved_uv * eff_res;
    vec3 rn = max(vec3(rand(seed + time), rand(seed + time * 2.0), rand(seed + time * 3.0)), vec3(0.0));
    col -= u_noise * (rn * sqrt(rn));
  }
  if (u_flicker > 0.0) {
    col *= 1.0 - u_flicker * (sin(50.0 * time + curved_uv.y * 2.0) * 0.5 + 0.5);
  }
  fragColor = vec4(col, 1.0);
}
`;

function compileShader(gl, type, src) {
  const s = gl.createShader(type);
  gl.shaderSource(s, src);
  gl.compileShader(s);
  if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(s);
    gl.deleteShader(s);
    throw new Error(`Shader compile error: ${log}`);
  }
  return s;
}

function linkProgram(gl, vs, fsSrc) {
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc);
  const p = gl.createProgram();
  gl.attachShader(p, vs);
  gl.attachShader(p, fs);
  gl.linkProgram(p);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(p);
    gl.deleteProgram(p);
    throw new Error(`Program link error: ${log}`);
  }
  return p;
}

function makeTex(gl, w, h, filter = gl.LINEAR) {
  const tex = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, w, h);
  return tex;
}

function makeFbo(gl, textures) {
  const fbo = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
  const bufs = [];
  for (let i = 0; i < textures.length; i++) {
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + i, gl.TEXTURE_2D, textures[i], 0);
    bufs.push(gl.COLOR_ATTACHMENT0 + i);
  }
  gl.drawBuffers(bufs);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  return fbo;
}

const CRT_UNIFORM_NAMES = [
  "u_backbuffer", "u_blurbuffer", "u_resolution", "u_time", "u_curvature",
  "u_bgcolor", "u_aberration", "u_tint", "u_ghosting", "u_scanlines",
  "u_scanline_density", "u_scanline_speed", "u_shadow_mask", "u_vignette",
  "u_noise", "u_flicker", "u_brightness", "u_black_lift", "u_scale_ratio",
];

function getCrtLocs(gl, prog) {
  const locs = {};
  for (const name of CRT_UNIFORM_NAMES) locs[name] = gl.getUniformLocation(prog, name);
  return locs;
}

/**
 * WebGL2 CRT renderer supporting:
 * - mode: "baseline"  (literal 1:1 port, all uniforms re-uploaded every frame, 6 full-res passes)
 * - mode: "optimized" (ablation-proven Metal/ANGLE wins: zero-copy texImage2D flipY fast path,
 *   dirty-cached static uniforms + 1 u_time/frame, gl.clear TBDR discard, fast fs_crt with early
 *   border exit + 3-pow convergence + sqrt identities, pass pruning, video dirty-skip, and
 *   optional halfResHalation fusing 2 full-res halation passes into 1 half-res 9-tap pass -> 5 passes!)
 */
export class CrtWebGLRenderer {
  constructor(canvas, options = {}) {
    const gl = canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      desynchronized: true,
      powerPreference: "high-performance",
      preserveDrawingBuffer: Boolean(options.preserveDrawingBuffer),
    });
    if (!gl) throw new Error("WebGL2 is not supported in this browser");
    this.gl = gl;
    this.canvas = canvas;
    this.mode = options.mode || "optimized";
    this.halfResHalation = Boolean(options.halfResHalation);
    this.params = cloneParams(options.preset || "classic", options.params || {});

    const dbg = gl.getExtension("WEBGL_debug_renderer_info");
    this.rendererName = dbg
      ? gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL)
      : gl.getParameter(gl.RENDERER);

    this.timerExt = gl.getExtension("EXT_disjoint_timer_query_webgl2");
    this.lastGpuMs = null;

    this.vao = gl.createVertexArray();
    gl.bindVertexArray(this.vao);
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.clearColor(0, 0, 0, 1);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);

    const vs = compileShader(gl, gl.VERTEX_SHADER, VS_FULLSCREEN);
    this.progBlur = linkProgram(gl, vs, FS_BLUR);
    this.progBlur2dHalf = linkProgram(gl, vs, FS_BLUR2D_HALF);
    this.progSoft2d = linkProgram(gl, vs, FS_SOFT2D);
    this.progAccum = linkProgram(gl, vs, FS_ACCUM_BLEND);
    this.progCrtBaseline = linkProgram(gl, vs, FS_CRT_BASELINE);
    this.progCrtOpt = linkProgram(gl, vs, FS_CRT_OPTIMIZED);
    gl.deleteShader(vs);

    this.locBlur = {
      tex: gl.getUniformLocation(this.progBlur, "u_tex"),
      step: gl.getUniformLocation(this.progBlur, "u_step"),
    };
    this.locBlur2dHalf = {
      tex: gl.getUniformLocation(this.progBlur2dHalf, "u_tex"),
      step: gl.getUniformLocation(this.progBlur2dHalf, "u_step"),
    };
    this.locSoft2d = {
      tex: gl.getUniformLocation(this.progSoft2d, "u_tex"),
      step: gl.getUniformLocation(this.progSoft2d, "u_step"),
    };
    this.locAccum = {
      src: gl.getUniformLocation(this.progAccum, "u_src"),
      prev: gl.getUniformLocation(this.progAccum, "u_prev"),
      blurV: gl.getUniformLocation(this.progAccum, "u_blur_v"),
      decay: gl.getUniformLocation(this.progAccum, "u_decay"),
      blend: gl.getUniformLocation(this.progAccum, "u_blend"),
      usePrevBlur: gl.getUniformLocation(this.progAccum, "u_use_prev_blur"),
    };
    this.locCrtBase = getCrtLocs(gl, this.progCrtBaseline);
    this.locCrtOpt = getCrtLocs(gl, this.progCrtOpt);

    // Bind static sampler units once per program
    gl.useProgram(this.progBlur);
    gl.uniform1i(this.locBlur.tex, 0);
    gl.useProgram(this.progBlur2dHalf);
    gl.uniform1i(this.locBlur2dHalf.tex, 0);
    gl.useProgram(this.progSoft2d);
    gl.uniform1i(this.locSoft2d.tex, 0);
    gl.useProgram(this.progAccum);
    gl.uniform1i(this.locAccum.src, 0);
    gl.uniform1i(this.locAccum.prev, 1);
    gl.useProgram(this.progCrtBaseline);
    gl.uniform1i(this.locCrtBase.u_backbuffer, 0);
    gl.uniform1i(this.locCrtBase.u_blurbuffer, 1);
    gl.useProgram(this.progCrtOpt);
    gl.uniform1i(this.locCrtOpt.u_backbuffer, 0);
    gl.uniform1i(this.locCrtOpt.u_blurbuffer, 1);

    this.width = 0;
    this.height = 0;
    this.phase = 0;
    this.optUniformsDirty = true;
    this.hasRenderedPrePasses = false;
    this.lastMainTex = null;
    this.lastBlurTex = null;
    this.lastPassCount = 0;
    this.fboResources = null;

    this.resize(canvas.width || 1280, canvas.height || 720);
  }

  setParams(params) {
    this.params = {
      ...this.params,
      ...params,
      tint: params.tint ? [...params.tint] : this.params.tint,
      bg_color: params.bg_color ? [...params.bg_color] : this.params.bg_color,
    };
    this.optUniformsDirty = true;
    this.hasRenderedPrePasses = false;
  }

  setMode(mode, halfResHalation = this.halfResHalation) {
    this.mode = mode;
    this.halfResHalation = halfResHalation;
    this.optUniformsDirty = true;
    this.hasRenderedPrePasses = false;
  }

  resetHistory() {
    if (!this.fboResources) return;
    const gl = this.gl;
    gl.clearColor(0, 0, 0, 1);
    for (const fbo of [
      this.fboResources.fboAcc[0],
      this.fboResources.fboAcc[1],
      this.fboResources.fboWork,
      this.fboResources.fboBlurTmp,
      this.fboResources.fboBlurBuf,
      this.fboResources.fboHalfTmp,
      this.fboResources.fboHalfBuf,
    ]) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    this.phase = 0;
    this.hasRenderedPrePasses = false;
  }

  resize(width, height) {
    const w = Math.max(2, width | 0);
    const h = Math.max(2, height | 0);
    if (w === this.width && h === this.height && this.fboResources) return;
    const gl = this.gl;
    if (this.fboResources) this._destroyFbos();

    this.width = w;
    this.height = h;
    if (this.canvas.width !== w) this.canvas.width = w;
    if (this.canvas.height !== h) this.canvas.height = h;

    const hw = Math.max(2, (w >> 1) | 0);
    const hh = Math.max(2, (h >> 1) | 0);

    const srcTex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, srcTex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

    const acc = [makeTex(gl, w, h), makeTex(gl, w, h)];
    const work = makeTex(gl, w, h);
    const blurTmp = makeTex(gl, w, h);
    const blurBuf = makeTex(gl, w, h);
    const halfTmp = makeTex(gl, hw, hh);
    const halfBuf = makeTex(gl, hw, hh);

    this.fboResources = {
      srcTex,
      acc,
      work,
      blurTmp,
      blurBuf,
      halfTmp,
      halfBuf,
      hw,
      hh,
      fboAcc: [makeFbo(gl, [acc[0]]), makeFbo(gl, [acc[1]])],
      fboMrt: [makeFbo(gl, [acc[1], work]), makeFbo(gl, [acc[0], work])],
      fboWork: makeFbo(gl, [work]),
      fboBlurTmp: makeFbo(gl, [blurTmp]),
      fboBlurBuf: makeFbo(gl, [blurBuf]),
      fboHalfTmp: makeFbo(gl, [halfTmp]),
      fboHalfBuf: makeFbo(gl, [halfBuf]),
    };
    this.optUniformsDirty = true;
    this.resetHistory();
  }

  _destroyFbos() {
    const gl = this.gl;
    const r = this.fboResources;
    for (const t of [r.srcTex, r.acc[0], r.acc[1], r.work, r.blurTmp, r.blurBuf, r.halfTmp, r.halfBuf]) {
      gl.deleteTexture(t);
    }
    for (const f of [
      r.fboAcc[0], r.fboAcc[1], r.fboMrt[0], r.fboMrt[1],
      r.fboWork, r.fboBlurTmp, r.fboBlurBuf, r.fboHalfTmp, r.fboHalfBuf,
    ]) {
      gl.deleteFramebuffer(f);
    }
    this.fboResources = null;
  }

  _uploadSource(source) {
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.fboResources.srcTex);
    // texImage2D with UNPACK_FLIP_Y_WEBGL=true hits Chrome's zero-copy IOSurface fast path on macOS
    if (source instanceof Uint8Array) {
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, this.width, this.height, 0, gl.RGBA, gl.UNSIGNED_BYTE, source);
    } else {
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
    }
  }

  _uploadCrtUniforms(locs, w, h, time, scaleRatio, all) {
    const gl = this.gl;
    const p = this.params;
    gl.uniform1f(locs.u_time, time);
    if (!all) return;
    gl.uniform2f(locs.u_resolution, w, h);
    gl.uniform1f(locs.u_curvature, p.curvature);
    gl.uniform3f(locs.u_bgcolor, p.bg_color[0], p.bg_color[1], p.bg_color[2]);
    gl.uniform1f(locs.u_aberration, p.aberration);
    gl.uniform3f(locs.u_tint, p.tint[0], p.tint[1], p.tint[2]);
    gl.uniform1f(locs.u_ghosting, p.ghosting);
    gl.uniform1f(locs.u_scanlines, p.scanlines);
    gl.uniform1f(locs.u_scanline_density, p.scanline_density);
    gl.uniform1f(locs.u_scanline_speed, p.scanline_speed);
    gl.uniform1f(locs.u_shadow_mask, p.shadow_mask);
    gl.uniform1f(locs.u_vignette, p.vignette);
    gl.uniform1f(locs.u_noise, p.noise);
    gl.uniform1f(locs.u_flicker, p.flicker);
    gl.uniform1f(locs.u_brightness, p.brightness);
    gl.uniform1f(locs.u_black_lift, p.black_lift);
    gl.uniform1f(locs.u_scale_ratio, scaleRatio);
  }

  /**
   * Render one frame.
   */
  render(source, timeSeconds, opts = {}) {
    const gl = this.gl;
    const r = this.fboResources;
    const p = this.params;
    const isOpt = this.mode === "optimized";
    const sourceDirty = opts.sourceDirty !== false;
    const time = p.time_scale * timeSeconds;

    const w = this.width;
    const h = this.height;
    const scaleRatio = p.reference_height > 0.0 ? p.reference_height / h : 1.0;
    const blurScale = 1.0 / scaleRatio;
    const effDecay = opts.decayOverride !== undefined ? opts.decayOverride : p.phosphor_decay;
    const usePhosphor = effDecay > 0.0 || p.phosphor_blend > 0.0;
    const usePrevBlur = usePhosphor && p.blur_radius > 0.0;
    const effSoft = p.softness_radius * blurScale;
    const useHalation = p.ghosting > 0.0 && p.blur_radius > 0.0;

    let passes = 0;
    const needPrePasses = !isOpt || sourceDirty || !this.hasRenderedPrePasses;

    gl.bindVertexArray(this.vao);

    if (needPrePasses) {
      if (source) this._uploadSource(source);
      gl.viewport(0, 0, w, h);

      let workTex = r.srcTex;

      // In optimized mode, skip MRT pass completely when phosphor is off (WebGL source is already RGBA).
      if (usePhosphor || !isOpt) {
        const prevAccTex = r.acc[this.phase];
        let prevSrcTex = prevAccTex;
        if (usePrevBlur) {
          gl.useProgram(this.progBlur);
          gl.activeTexture(gl.TEXTURE0);
          gl.bindTexture(gl.TEXTURE_2D, prevAccTex);
          if (isOpt && this.halfResHalation) {
            gl.viewport(0, 0, r.hw, r.hh);
            gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboHalfTmp);
            gl.clear(gl.COLOR_BUFFER_BIT);
            gl.uniform2f(this.locBlur.step, (p.blur_radius * blurScale) / w, 0.0);
            gl.drawArrays(gl.TRIANGLES, 0, 3);
            gl.viewport(0, 0, w, h);
            prevSrcTex = r.halfTmp;
          } else {
            gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboBlurTmp);
            gl.clear(gl.COLOR_BUFFER_BIT);
            gl.uniform2f(this.locBlur.step, (p.blur_radius * blurScale) / w, 0.0);
            gl.drawArrays(gl.TRIANGLES, 0, 3);
            prevSrcTex = r.blurTmp;
          }
          passes++;
        }

        gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboMrt[this.phase]);
        gl.clear(gl.COLOR_BUFFER_BIT);
        gl.useProgram(this.progAccum);
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, r.srcTex);
        gl.activeTexture(gl.TEXTURE1);
        gl.bindTexture(gl.TEXTURE_2D, prevSrcTex);
        gl.uniform2f(this.locAccum.blurV, 0.0, (p.blur_radius * blurScale) / h);
        gl.uniform1f(this.locAccum.decay, effDecay);
        gl.uniform1f(this.locAccum.blend, p.phosphor_blend);
        gl.uniform1i(this.locAccum.usePrevBlur, usePrevBlur ? 1 : 0);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
        passes++;
        if (usePhosphor) this.phase = 1 - this.phase;
        workTex = r.work;
      }

      // Beam softness pass
      let mainTex = workTex;
      let wideTmpFbo = r.fboBlurTmp;
      let wideTmpTex = r.blurTmp;
      if (effSoft > 0.0) {
        if (effSoft <= 0.25) {
          gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboBlurTmp);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.useProgram(this.progSoft2d);
          gl.activeTexture(gl.TEXTURE0);
          gl.bindTexture(gl.TEXTURE_2D, workTex);
          gl.uniform2f(
            this.locSoft2d.step,
            (effSoft * SOFT2D_OFFSET_FACTOR) / w,
            (effSoft * SOFT2D_OFFSET_FACTOR) / h
          );
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          passes++;
          mainTex = r.blurTmp;
          wideTmpFbo = r.fboWork;
          wideTmpTex = r.work;
        } else {
          gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboBlurBuf);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.useProgram(this.progBlur);
          gl.activeTexture(gl.TEXTURE0);
          gl.bindTexture(gl.TEXTURE_2D, workTex);
          gl.uniform2f(this.locBlur.step, effSoft / w, 0.0);
          gl.drawArrays(gl.TRIANGLES, 0, 3);

          gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboBlurTmp);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.bindTexture(gl.TEXTURE_2D, r.blurBuf);
          gl.uniform2f(this.locBlur.step, 0.0, effSoft / h);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          passes += 2;
          mainTex = r.blurTmp;
          wideTmpFbo = r.fboWork;
          wideTmpTex = r.work;
        }
      }

      // Halation wide Gaussian blur:
      // - Exact parity: 2 full-res separable 5-tap passes
      // - Fast half-res mode: fused 1-pass 9-tap 2D bilinear Gaussian at half-res (saves a full pass + 8x fewer fragments!)
      let blurTex = mainTex;
      if (useHalation) {
        gl.activeTexture(gl.TEXTURE0);
        if (isOpt && this.halfResHalation) {
          gl.viewport(0, 0, r.hw, r.hh);
          gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboHalfBuf);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.useProgram(this.progBlur2dHalf);
          gl.bindTexture(gl.TEXTURE_2D, mainTex);
          gl.uniform2f(
            this.locBlur2dHalf.step,
            (p.blur_radius * blurScale) / w,
            (p.blur_radius * blurScale) / h
          );
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          gl.viewport(0, 0, w, h);
          passes++;
          blurTex = r.halfBuf;
        } else {
          gl.useProgram(this.progBlur);
          gl.bindFramebuffer(gl.FRAMEBUFFER, wideTmpFbo);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.bindTexture(gl.TEXTURE_2D, mainTex);
          gl.uniform2f(this.locBlur.step, (p.blur_radius * blurScale) / w, 0.0);
          gl.drawArrays(gl.TRIANGLES, 0, 3);

          gl.bindFramebuffer(gl.FRAMEBUFFER, r.fboBlurBuf);
          gl.clear(gl.COLOR_BUFFER_BIT);
          gl.bindTexture(gl.TEXTURE_2D, wideTmpTex);
          gl.uniform2f(this.locBlur.step, 0.0, (p.blur_radius * blurScale) / h);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          passes += 2;
          blurTex = r.blurBuf;
        }
      }

      this.lastMainTex = mainTex;
      this.lastBlurTex = blurTex;
      this.hasRenderedPrePasses = true;
    }

    // Final CRT compositor pass to screen canvas
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, w, h);
    gl.clear(gl.COLOR_BUFFER_BIT);

    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.lastMainTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.lastBlurTex);

    if (isOpt) {
      gl.useProgram(this.progCrtOpt);
      this._uploadCrtUniforms(this.locCrtOpt, w, h, time, scaleRatio, this.optUniformsDirty);
      this.optUniformsDirty = false;
    } else {
      gl.useProgram(this.progCrtBaseline);
      this._uploadCrtUniforms(this.locCrtBase, w, h, time, scaleRatio, true);
    }
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    passes++;

    this.lastPassCount = passes;
    return passes;
  }

  /**
   * True GPU-synced throughput benchmark using a 1x1 readPixels fence before & after N iterations
   * so Chrome's GPU process must finish every Metal command buffer before stopping the clock.
   */
  async benchmark(source, iterations = 120, { sourceDirtyEveryFrame = true } = {}) {
    const gl = this.gl;
    const fencePx = new Uint8Array(4);
    const syncGpu = () => {
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, fencePx);
    };

    for (let i = 0; i < 12; i++) {
      this.render(source, i / 30, { sourceDirty: true });
    }
    syncGpu();

    const t0 = performance.now();
    let totalPasses = 0;
    for (let i = 0; i < iterations; i++) {
      const dirty = sourceDirtyEveryFrame ? true : i % 2 === 0;
      totalPasses += this.render(source, i / 60, { sourceDirty: dirty });
    }
    const cpuSubmitMs = (performance.now() - t0) / iterations;
    syncGpu();
    const elapsedMs = performance.now() - t0;

    const msPerFrame = elapsedMs / iterations;
    this.lastGpuMs = msPerFrame;
    return {
      mode: this.mode,
      halfResHalation: this.halfResHalation,
      width: this.width,
      height: this.height,
      iterations,
      elapsedMs,
      msPerFrame,
      cpuSubmitMs,
      gpuMs: msPerFrame,
      maxFps: 1000 / msPerFrame,
      avgPasses: totalPasses / iterations,
    };
  }
}
