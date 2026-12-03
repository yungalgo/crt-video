use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum Preset {
    /// Exact 1:1 match of the classic code4fukui / Mattias Gustavsson crtview look.
    Classic,
    /// Lighter CRT treatment with gentler curvature, scanlines, and phosphor glow.
    Subtle,
    /// Stronger retro arcade look with deeper scanlines, curvature, and phosphor trails.
    Arcade,
    /// Neutral color tint with crisp scanlines and zero RF noise/flicker (great for UI demos).
    Clean,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CrtParams {
    /// Blend between flat UV (0.0) and barrel-curved UV (1.0). Classic = 0.6.
    pub curvature: f32,
    /// Temporal phosphor accumulation retention per frame (0.0..1.0). Classic = 0.96.
    pub phosphor_decay: f32,
    /// Blend weight of persisted phosphor buffer (0.0..1.0). Classic = 0.32.
    pub phosphor_blend: f32,
    /// RGB convergence offset & horizontal wobble multiplier. Classic = 1.0.
    pub aberration: f32,
    /// Blurred RGB ghosting/halation strength. Classic = 0.15.
    pub ghosting: f32,
    /// Scanline depth multiplier (0.0 = off, 1.0 = classic).
    pub scanlines: f32,
    /// Scanline frequency factor (classic = 1.5 rad/px).
    pub scanline_density: f32,
    /// Scanline vertical scroll speed multiplier (classic = 6.0; 0.0 = stationary).
    pub scanline_speed: f32,
    /// Vertical 3-pixel shadow mask strength (0.0 = off, 0.23 = classic).
    pub shadow_mask: f32,
    /// Corner vignette strength (0.0 = off, 1.0 = classic).
    pub vignette: f32,
    /// Animated RF noise intensity (0.0 = off, 0.015 = classic).
    pub noise: f32,
    /// Subtle 50 rad/s brightness flicker amplitude (0.0 = off, 0.004 = classic).
    pub flicker: f32,
    /// Wide halation/phosphor Gaussian blur radius in pixels (0.0 = off, 1.0 = classic).
    pub blur_radius: f32,
    /// Subtle CRT beam softness blur radius in pixels (0.0 = off, 0.17 = classic).
    pub softness_radius: f32,
    /// RGB phosphor color balance multiplier (classic = [0.95, 1.05, 0.95]).
    pub tint: [f32; 3],
    /// Pre-filmic linear brightness gain (classic = 1.25).
    pub brightness: f32,
    /// Dark-level phosphor floor lift (classic = 0.02).
    pub black_lift: f32,
    /// Global shader animation clock scale (classic = 1.5).
    pub time_scale: f32,
    /// Border background RGB color outside the curved screen in 0.0..1.0. Classic = [0, 0, 0].
    pub bg_color: [f32; 3],
    /// Optional reference height (e.g. 720 or 1080) for resolution-independent scanlines/blur.
    /// 0.0 uses native output pixel dimensions (exact classic behavior).
    pub reference_height: f32,
}

impl Default for CrtParams {
    fn default() -> Self {
        Self::from_preset(Preset::Classic)
    }
}

impl CrtParams {
    pub fn from_preset(preset: Preset) -> Self {
        let classic = Self {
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
        };

        match preset {
            Preset::Classic => classic,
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
                ..classic
            },
            Preset::Arcade => Self {
                curvature: 0.85,
                phosphor_decay: 0.97,
                phosphor_blend: 0.42,
                aberration: 1.35,
                ghosting: 0.22,
                shadow_mask: 0.30,
                noise: 0.022,
                flicker: 0.006,
                ..classic
            },
            Preset::Clean => Self {
                curvature: 0.35,
                phosphor_decay: 0.0,
                phosphor_blend: 0.0,
                aberration: 0.35,
                ghosting: 0.06,
                scanlines: 0.6,
                scanline_speed: 0.0,
                shadow_mask: 0.12,
                vignette: 0.6,
                noise: 0.0,
                flicker: 0.0,
                softness_radius: 0.0,
                tint: [1.0, 1.0, 1.0],
                black_lift: 0.005,
                ..classic
            },
        }
    }

    pub fn apply_patch(&mut self, patch: &CrtParamsPatch) {
        if let Some(v) = patch.curvature {
            self.curvature = v;
        }
        if let Some(v) = patch.phosphor_decay {
            self.phosphor_decay = v;
        }
        if let Some(v) = patch.phosphor_blend {
            self.phosphor_blend = v;
        }
        if let Some(v) = patch.aberration {
            self.aberration = v;
        }
        if let Some(v) = patch.ghosting {
            self.ghosting = v;
        }
        if let Some(v) = patch.scanlines {
            self.scanlines = v;
        }
        if let Some(v) = patch.scanline_density {
            self.scanline_density = v;
        }
        if let Some(v) = patch.scanline_speed {
            self.scanline_speed = v;
        }
        if let Some(v) = patch.shadow_mask {
            self.shadow_mask = v;
        }
        if let Some(v) = patch.vignette {
            self.vignette = v;
        }
        if let Some(v) = patch.noise {
            self.noise = v;
        }
        if let Some(v) = patch.flicker {
            self.flicker = v;
        }
        if let Some(v) = patch.blur_radius {
            self.blur_radius = v;
        }
        if let Some(v) = patch.softness_radius {
            self.softness_radius = v;
        }
        if let Some(v) = patch.tint {
            self.tint = v;
        }
        if let Some(v) = patch.brightness {
            self.brightness = v;
        }
        if let Some(v) = patch.black_lift {
            self.black_lift = v;
        }
        if let Some(v) = patch.time_scale {
            self.time_scale = v;
        }
        if let Some(v) = patch.bg_color {
            self.bg_color = v;
        }
        if let Some(v) = patch.reference_height {
            self.reference_height = v;
        }
    }

    pub fn validate(&self) -> Result<()> {
        let check_finite = |name: &str, v: f32| -> Result<()> {
            if !v.is_finite() {
                bail!("Parameter '{name}' must be a finite number");
            }
            Ok(())
        };
        let check_non_neg = |name: &str, v: f32| -> Result<()> {
            check_finite(name, v)?;
            if v < 0.0 {
                bail!("Parameter '{name}' must be >= 0.0 (got {v})");
            }
            Ok(())
        };
        let check_unit = |name: &str, v: f32| -> Result<()> {
            check_finite(name, v)?;
            if !(0.0..=1.0).contains(&v) {
                bail!("Parameter '{name}' must be in 0.0..=1.0 (got {v})");
            }
            Ok(())
        };

        check_non_neg("curvature", self.curvature)?;
        check_unit("phosphor_decay", self.phosphor_decay)?;
        check_unit("phosphor_blend", self.phosphor_blend)?;
        check_non_neg("aberration", self.aberration)?;
        check_non_neg("ghosting", self.ghosting)?;
        check_unit("scanlines", self.scanlines)?;
        check_non_neg("scanline_density", self.scanline_density)?;
        check_finite("scanline_speed", self.scanline_speed)?;
        check_unit("shadow_mask", self.shadow_mask)?;
        check_unit("vignette", self.vignette)?;
        check_non_neg("noise", self.noise)?;
        check_unit("flicker", self.flicker)?;
        check_non_neg("blur_radius", self.blur_radius)?;
        check_non_neg("softness_radius", self.softness_radius)?;
        check_non_neg("brightness", self.brightness)?;
        check_non_neg("black_lift", self.black_lift)?;
        check_finite("time_scale", self.time_scale)?;
        check_non_neg("reference_height", self.reference_height)?;
        for (i, c) in self.tint.iter().enumerate() {
            check_non_neg(&format!("tint[{i}]"), *c)?;
        }
        for (i, c) in self.bg_color.iter().enumerate() {
            check_unit(&format!("bg_color[{i}]"), *c)?;
        }
        Ok(())
    }
}

/// Partial override layer used for JSON config files and CLI flags.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrtParamsPatch {
    pub curvature: Option<f32>,
    pub phosphor_decay: Option<f32>,
    pub phosphor_blend: Option<f32>,
    pub aberration: Option<f32>,
    pub ghosting: Option<f32>,
    pub scanlines: Option<f32>,
    pub scanline_density: Option<f32>,
    pub scanline_speed: Option<f32>,
    pub shadow_mask: Option<f32>,
    pub vignette: Option<f32>,
    pub noise: Option<f32>,
    pub flicker: Option<f32>,
    pub blur_radius: Option<f32>,
    pub softness_radius: Option<f32>,
    pub tint: Option<[f32; 3]>,
    pub brightness: Option<f32>,
    pub black_lift: Option<f32>,
    pub time_scale: Option<f32>,
    pub bg_color: Option<[f32; 3]>,
    pub reference_height: Option<f32>,
}

impl CrtParamsPatch {
    pub fn from_json_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("Failed to parse CRT config JSON {}", path.display()))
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

pub fn parse_rgb_triple(raw: &str) -> Result<[f32; 3]> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        bail!(
            "Invalid RGB triple '{raw}': expected 3 comma-separated floats (e.g. 0.95,1.05,0.95)"
        );
    }
    let r: f32 = parts[0]
        .parse()
        .with_context(|| format!("Invalid red channel in '{raw}'"))?;
    let g: f32 = parts[1]
        .parse()
        .with_context(|| format!("Invalid green channel in '{raw}'"))?;
    let b: f32 = parts[2]
        .parse()
        .with_context(|| format!("Invalid blue channel in '{raw}'"))?;
    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
        bail!("RGB triple '{raw}' contains non-finite values");
    }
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

    #[test]
    fn parses_rgb_triples() {
        assert_eq!(
            parse_rgb_triple("0.95, 1.05, 0.95").unwrap(),
            [0.95, 1.05, 0.95]
        );
        assert!(parse_rgb_triple("1,2").is_err());
    }

    #[test]
    fn partial_patch_preserves_preset_defaults() {
        let mut params = CrtParams::from_preset(Preset::Subtle);
        let patch: CrtParamsPatch = serde_json::from_str(r#"{"curvature": 0.42}"#).unwrap();
        params.apply_patch(&patch);
        assert_eq!(params.curvature, 0.42);
        // Subtle preset values remain intact.
        assert_eq!(params.scanlines, 0.55);
        assert_eq!(params.phosphor_decay, 0.85);
    }

    #[test]
    fn validates_presets_and_rejects_bad_ranges() {
        for preset in [
            Preset::Classic,
            Preset::Subtle,
            Preset::Arcade,
            Preset::Clean,
        ] {
            CrtParams::from_preset(preset).validate().unwrap();
        }
        let bad = CrtParams {
            phosphor_decay: 1.5,
            ..Default::default()
        };
        assert!(bad.validate().is_err());

        let nan = CrtParams {
            curvature: f32::NAN,
            ..Default::default()
        };
        assert!(nan.validate().is_err());
    }
}
