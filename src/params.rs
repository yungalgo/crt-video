use anyhow::{Result, bail};
use clap::ValueEnum;

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum Preset {
    /// Exact 1:1 match of the classic code4fukui / Mattias Gustavsson crtview look.
    Classic,
    /// Lighter CRT treatment with gentler curvature, scanlines, and phosphor glow.
    Subtle,
    /// Stronger retro arcade look with deeper scanlines, curvature, and phosphor trails.
    Arcade,
}

#[derive(Debug, Clone, Copy)]
pub struct CrtParams {
    /// Blend between flat UV (0.0) and barrel-curved UV (1.0). Classic = 0.6.
    pub curvature: f32,
    /// Phosphor accumulation retention per frame (0.0..1.0). Classic = 0.96.
    pub phosphor_decay: f32,
    /// Blend weight of persisted phosphor buffer (0.0..1.0). Classic = 0.32.
    pub phosphor_blend: f32,
    /// RGB convergence offset & horizontal wobble multiplier. Classic = 1.0.
    pub aberration: f32,
    /// Blurred RGB ghosting/halation strength. Classic = 0.15.
    pub ghosting: f32,
    /// Scanline intensity multiplier (0.0 = off, 1.0 = classic).
    pub scanlines: f32,
    /// Vertical 3-pixel shadow mask strength (0.0 = off, 0.23 = classic).
    pub shadow_mask: f32,
    /// Corner vignette strength (0.0 = off, 1.0 = classic).
    pub vignette: f32,
    /// Animated RF noise intensity. Classic = 0.015.
    pub noise: f32,
    /// Subtle 50 rad/s brightness flicker amplitude. Classic = 0.004.
    pub flicker: f32,
    /// Border background RGB color in 0.0..1.0. Classic = [0, 0, 0].
    pub bg_color: [f32; 3],
    /// Optional reference height (e.g. 720 or 1080) for resolution-independent scanlines/blur.
    /// 0.0 uses native video pixel dimensions (exact classic behavior).
    pub reference_height: f32,
}

impl CrtParams {
    pub fn from_preset(preset: Preset) -> Self {
        match preset {
            Preset::Classic => Self {
                curvature: 0.6,
                phosphor_decay: 0.96,
                phosphor_blend: 0.32,
                aberration: 1.0,
                ghosting: 0.15,
                scanlines: 1.0,
                shadow_mask: 0.23,
                vignette: 1.0,
                noise: 0.015,
                flicker: 0.004,
                bg_color: [0.0, 0.0, 0.0],
                reference_height: 0.0,
            },
            Preset::Subtle => Self {
                curvature: 0.3,
                phosphor_decay: 0.85,
                phosphor_blend: 0.18,
                aberration: 0.5,
                ghosting: 0.08,
                scanlines: 0.55,
                shadow_mask: 0.12,
                vignette: 0.65,
                noise: 0.008,
                flicker: 0.002,
                bg_color: [0.0, 0.0, 0.0],
                reference_height: 0.0,
            },
            Preset::Arcade => Self {
                curvature: 0.85,
                phosphor_decay: 0.97,
                phosphor_blend: 0.42,
                aberration: 1.35,
                ghosting: 0.22,
                scanlines: 1.0,
                shadow_mask: 0.30,
                vignette: 1.0,
                noise: 0.022,
                flicker: 0.006,
                bg_color: [0.0, 0.0, 0.0],
                reference_height: 0.0,
            },
        }
    }
}

pub fn parse_hex_color(raw: &str) -> Result<[f32; 3]> {
    let hex = raw.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Invalid hex color '{raw}': expected 6 hex digits (e.g. #000000)");
    }
    let r = u8::from_str_radix(&hex[0..2], 16)? as f32 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16)? as f32 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16)? as f32 / 255.0;
    Ok([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex_color("#000000").unwrap(), [0.0, 0.0, 0.0]);
        assert_eq!(parse_hex_color("ffffff").unwrap(), [1.0, 1.0, 1.0]);
        assert!(parse_hex_color("#fff").is_err());
        assert!(parse_hex_color("zzzzzz").is_err());
    }
}
