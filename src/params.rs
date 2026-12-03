use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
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
    pub curvature: f32,
    pub phosphor_decay: f32,
    pub phosphor_blend: f32,
    pub aberration: f32,
    pub ghosting: f32,
    pub scanlines: f32,
    pub scanline_density: f32,
    pub scanline_speed: f32,
    pub shadow_mask: f32,
    pub vignette: f32,
    pub noise: f32,
    pub flicker: f32,
    pub blur_radius: f32,
    pub softness_radius: f32,
    pub tint: [f32; 3],
    pub brightness: f32,
    pub black_lift: f32,
    pub time_scale: f32,
    pub bg_color: [f32; 3],
    pub reference_height: f32,
}

impl Default for CrtParams {
    fn default() -> Self {
        Self::from_preset(Preset::Classic)
    }
}

/// Shared override schema for both JSON config files (`--config`) and CLI flags.
#[derive(Debug, Clone, Default, Args, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrtParamsPatch {
    /// Barrel curvature blend (0.0 = flat, 0.6 = classic, 1.0 = full).
    #[arg(long)]
    pub curvature: Option<f32>,
    /// Temporal phosphor decay retention (0.0..1.0, classic = 0.96).
    #[arg(long)]
    pub phosphor_decay: Option<f32>,
    /// Persisted phosphor blend weight (0.0..1.0, classic = 0.32).
    #[arg(long)]
    pub phosphor_blend: Option<f32>,
    /// RGB convergence offset & wobble multiplier (0.0 = off, 1.0 = classic).
    #[arg(long)]
    pub aberration: Option<f32>,
    /// Blurred RGB ghosting/halation intensity (0.0 = off, 0.15 = classic).
    #[arg(long)]
    pub ghosting: Option<f32>,
    /// Scanline intensity (0.0 = off, 1.0 = classic).
    #[arg(long)]
    pub scanlines: Option<f32>,
    /// Scanline density factor (classic = 1.5).
    #[arg(long)]
    pub scanline_density: Option<f32>,
    /// Scanline roll speed (classic = 6.0; 0.0 = static).
    #[arg(long)]
    pub scanline_speed: Option<f32>,
    /// Vertical shadow mask strength (0.0 = off, 0.23 = classic).
    #[arg(long)]
    pub shadow_mask: Option<f32>,
    /// Vignette intensity (0.0 = off, 1.0 = classic).
    #[arg(long)]
    pub vignette: Option<f32>,
    /// RF noise intensity (0.0 = off, 0.015 = classic).
    #[arg(long)]
    pub noise: Option<f32>,
    /// Subtle brightness flicker amplitude (0.0 = off, 0.004 = classic).
    #[arg(long)]
    pub flicker: Option<f32>,
    /// Wide halation/phosphor Gaussian blur radius in pixels (0.0 = off, 1.0 = classic).
    #[arg(long)]
    pub blur_radius: Option<f32>,
    /// Beam softness blur radius in pixels (0.0 = off, 0.17 = classic).
    #[arg(long)]
    pub softness_radius: Option<f32>,
    /// RGB phosphor color tint as R,G,B floats (classic = 0.95,1.05,0.95; neutral = 1,1,1).
    #[arg(long, value_parser = parse_rgb_triple)]
    pub tint: Option<[f32; 3]>,
    /// Pre-filmic brightness gain (classic = 1.25).
    #[arg(long)]
    pub brightness: Option<f32>,
    /// Dark-level phosphor floor lift (classic = 0.02).
    #[arg(long)]
    pub black_lift: Option<f32>,
    /// Global shader animation speed scale (classic = 1.5).
    #[arg(long)]
    pub time_scale: Option<f32>,
    /// Border background hex color outside curved screen (default: #000000).
    #[arg(long, value_parser = parse_hex_color)]
    pub bg_color: Option<[f32; 3]>,
    /// Optional reference height (e.g. 720 or 1080) for resolution-independent scanlines/blur.
    #[arg(long)]
    pub reference_height: Option<f32>,
}

macro_rules! apply_fields {
    ($dst:expr, $patch:expr, $($field:ident),+ $(,)?) => {
        $(if let Some(v) = $patch.$field { $dst.$field = v; })+
    };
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
        apply_fields!(
            self,
            patch,
            curvature,
            phosphor_decay,
            phosphor_blend,
            aberration,
            ghosting,
            scanlines,
            scanline_density,
            scanline_speed,
            shadow_mask,
            vignette,
            noise,
            flicker,
            blur_radius,
            softness_radius,
            tint,
            brightness,
            black_lift,
            time_scale,
            bg_color,
            reference_height,
        );
    }

    pub fn validate(&self) -> Result<()> {
        for (name, v) in [
            ("curvature", self.curvature),
            ("aberration", self.aberration),
            ("ghosting", self.ghosting),
            ("scanline_density", self.scanline_density),
            ("noise", self.noise),
            ("blur_radius", self.blur_radius),
            ("softness_radius", self.softness_radius),
            ("brightness", self.brightness),
            ("black_lift", self.black_lift),
            ("reference_height", self.reference_height),
            ("tint[0]", self.tint[0]),
            ("tint[1]", self.tint[1]),
            ("tint[2]", self.tint[2]),
        ] {
            if !v.is_finite() || v < 0.0 {
                bail!("Parameter '{name}' must be finite and >= 0.0 (got {v})");
            }
        }
        for (name, v) in [
            ("phosphor_decay", self.phosphor_decay),
            ("phosphor_blend", self.phosphor_blend),
            ("scanlines", self.scanlines),
            ("shadow_mask", self.shadow_mask),
            ("vignette", self.vignette),
            ("flicker", self.flicker),
            ("bg_color[0]", self.bg_color[0]),
            ("bg_color[1]", self.bg_color[1]),
            ("bg_color[2]", self.bg_color[2]),
        ] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                bail!("Parameter '{name}' must be in 0.0..=1.0 (got {v})");
            }
        }
        for (name, v) in [
            ("scanline_speed", self.scanline_speed),
            ("time_scale", self.time_scale),
        ] {
            if !v.is_finite() {
                bail!("Parameter '{name}' must be finite");
            }
        }
        Ok(())
    }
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
    Ok([
        u8::from_str_radix(&hex[0..2], 16)? as f32 / 255.0,
        u8::from_str_radix(&hex[2..4], 16)? as f32 / 255.0,
        u8::from_str_radix(&hex[4..6], 16)? as f32 / 255.0,
    ])
}

pub fn parse_rgb_triple(raw: &str) -> Result<[f32; 3]> {
    let vals: Vec<f32> = raw
        .split(',')
        .map(|s| s.trim().parse::<f32>())
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("Invalid RGB triple '{raw}': expected R,G,B floats"))?;
    if vals.len() != 3 || vals.iter().any(|v| !v.is_finite()) {
        bail!("Invalid RGB triple '{raw}': expected 3 finite comma-separated floats");
    }
    Ok([vals[0], vals[1], vals[2]])
}
