use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

pub use crate::core::color::MaterialStyle;

pub const DEFAULT_TOML: &str = include_str!("../assets/default.toml");
pub const DEFAULT_FONT_FAMILY: &str = "MiSans";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum BgMode {
    Solid,
    Gradient,
    Image,
    Video,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Cover,
    Contain,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolutionTier {
    P720,
    P1080,
    K2,
    K4,
}

impl ResolutionTier {
    pub const ALL: &'static [Self] = &[Self::P720, Self::P1080, Self::K2, Self::K4];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&t| t == self).unwrap_or(1)
    }

    pub fn cycle(self, dir: i32) -> Self {
        let len = Self::ALL.len() as isize;
        let next = (self.index() as isize + dir.signum() as isize).rem_euclid(len) as usize;
        Self::ALL[next]
    }

    pub const fn tag(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::K2 => "2K",
            Self::K4 => "4K",
        }
    }

    pub const fn short_edge(self) -> u32 {
        match self {
            Self::P720 => 720,
            Self::P1080 => 1080,
            Self::K2 => 1440,
            Self::K4 => 2160,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AspectPreset {
    #[value(name = "16:9", alias = "16x9", alias = "landscape")]
    Ratio16x9,
    #[value(name = "9:16", alias = "9x16", alias = "portrait", alias = "vertical")]
    Ratio9x16,
    #[value(name = "3:4", alias = "3x4", alias = "xhs")]
    Ratio3x4,
    #[value(name = "4:5", alias = "4x5", alias = "ig")]
    Ratio4x5,
    #[value(name = "1:1", alias = "1x1", alias = "square")]
    Ratio1x1,
    #[value(name = "4:3", alias = "4x3")]
    Ratio4x3,
    #[value(name = "16:10", alias = "16x10")]
    Ratio16x10,
    #[value(name = "21:9", alias = "21x9", alias = "ultrawide")]
    Ratio21x9,
}

pub fn round_even_dimension(v: u32) -> u32 {
    let clamped = v.max(240);
    (clamped + 1) & !1
}

impl AspectPreset {
    pub const ALL: &'static [Self] = &[
        Self::Ratio16x9,
        Self::Ratio9x16,
        Self::Ratio3x4,
        Self::Ratio4x5,
        Self::Ratio1x1,
        Self::Ratio4x3,
        Self::Ratio16x10,
        Self::Ratio21x9,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&a| a == self).unwrap_or(0)
    }

    pub fn cycle(self, dir: i32) -> Self {
        let len = Self::ALL.len() as isize;
        let next = (self.index() as isize + dir.signum() as isize).rem_euclid(len) as usize;
        Self::ALL[next]
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::Ratio16x9 => "16:9",
            Self::Ratio9x16 => "9:16",
            Self::Ratio3x4 => "3:4",
            Self::Ratio4x5 => "4:5",
            Self::Ratio1x1 => "1:1",
            Self::Ratio4x3 => "4:3",
            Self::Ratio16x10 => "16:10",
            Self::Ratio21x9 => "21:9",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ratio16x9 => "16:9 横屏 (主流视频)",
            Self::Ratio9x16 => "9:16 竖屏 (抖音/Shorts)",
            Self::Ratio3x4 => "3:4 竖版 (小红书/图文)",
            Self::Ratio4x5 => "4:5 竖屏 (社媒卡片)",
            Self::Ratio1x1 => "1:1 方形 (Square)",
            Self::Ratio4x3 => "4:3 传统 (经典屏幕)",
            Self::Ratio16x10 => "16:10 宽屏 (笔记本/平板)",
            Self::Ratio21x9 => "21:9 超宽 (带鱼/电影)",
        }
    }

    pub const fn ratio_pair(self) -> (u32, u32) {
        match self {
            Self::Ratio16x9 => (16, 9),
            Self::Ratio9x16 => (9, 16),
            Self::Ratio3x4 => (3, 4),
            Self::Ratio4x5 => (4, 5),
            Self::Ratio1x1 => (1, 1),
            Self::Ratio4x3 => (4, 3),
            Self::Ratio16x10 => (16, 10),
            Self::Ratio21x9 => (21, 9),
        }
    }

    /// Standard even dimensions (H.264 `yuv420p` safe) for each `(AspectPreset, ResolutionTier)`.
    pub const fn resolution(self, tier: ResolutionTier) -> (u32, u32) {
        match (self, tier) {
            (Self::Ratio16x9, ResolutionTier::P720) => (1280, 720),
            (Self::Ratio16x9, ResolutionTier::P1080) => (1920, 1080),
            (Self::Ratio16x9, ResolutionTier::K2) => (2560, 1440),
            (Self::Ratio16x9, ResolutionTier::K4) => (3840, 2160),

            (Self::Ratio9x16, ResolutionTier::P720) => (720, 1280),
            (Self::Ratio9x16, ResolutionTier::P1080) => (1080, 1920),
            (Self::Ratio9x16, ResolutionTier::K2) => (1440, 2560),
            (Self::Ratio9x16, ResolutionTier::K4) => (2160, 3840),

            (Self::Ratio3x4, ResolutionTier::P720) => (720, 960),
            (Self::Ratio3x4, ResolutionTier::P1080) => (1080, 1440),
            (Self::Ratio3x4, ResolutionTier::K2) => (1440, 1920),
            (Self::Ratio3x4, ResolutionTier::K4) => (2160, 2880),

            (Self::Ratio4x5, ResolutionTier::P720) => (720, 900),
            (Self::Ratio4x5, ResolutionTier::P1080) => (1080, 1350),
            (Self::Ratio4x5, ResolutionTier::K2) => (1440, 1800),
            (Self::Ratio4x5, ResolutionTier::K4) => (2160, 2700),

            (Self::Ratio1x1, ResolutionTier::P720) => (720, 720),
            (Self::Ratio1x1, ResolutionTier::P1080) => (1080, 1080),
            (Self::Ratio1x1, ResolutionTier::K2) => (1440, 1440),
            (Self::Ratio1x1, ResolutionTier::K4) => (2160, 2160),

            (Self::Ratio4x3, ResolutionTier::P720) => (960, 720),
            (Self::Ratio4x3, ResolutionTier::P1080) => (1440, 1080),
            (Self::Ratio4x3, ResolutionTier::K2) => (1920, 1440),
            (Self::Ratio4x3, ResolutionTier::K4) => (2880, 2160),

            (Self::Ratio16x10, ResolutionTier::P720) => (1152, 720),
            (Self::Ratio16x10, ResolutionTier::P1080) => (1920, 1200),
            (Self::Ratio16x10, ResolutionTier::K2) => (2560, 1600),
            (Self::Ratio16x10, ResolutionTier::K4) => (3840, 2400),

            (Self::Ratio21x9, ResolutionTier::P720) => (1680, 720),
            (Self::Ratio21x9, ResolutionTier::P1080) => (2560, 1080),
            (Self::Ratio21x9, ResolutionTier::K2) => (3440, 1440),
            (Self::Ratio21x9, ResolutionTier::K4) => (3840, 1646),
        }
    }

    pub fn from_str_flexible(s: &str) -> Option<Self> {
        let norm: String = s
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        match norm.as_str() {
            "16:9" | "16/9" | "16x9" | "landscape" | "横屏" => Some(Self::Ratio16x9),
            "9:16" | "9/16" | "9x16" | "portrait" | "vertical" | "竖屏" => Some(Self::Ratio9x16),
            "3:4" | "3/4" | "3x4" | "xhs" | "竖版" | "小红书" => Some(Self::Ratio3x4),
            "4:5" | "4/5" | "4x5" | "ig" | "社媒" => Some(Self::Ratio4x5),
            "1:1" | "1/1" | "1x1" | "square" | "方形" => Some(Self::Ratio1x1),
            "4:3" | "4/3" | "4x3" => Some(Self::Ratio4x3),
            "16:10" | "16/10" | "16x10" => Some(Self::Ratio16x10),
            "21:9" | "21/9" | "21x9" | "ultrawide" | "超宽" | "带鱼屏" => Some(Self::Ratio21x9),
            _ => None,
        }
    }

    pub fn infer(w: u32, h: u32) -> (Option<Self>, ResolutionTier) {
        let w = w.max(1);
        let h = h.max(1);
        for &aspect in Self::ALL {
            for &tier in ResolutionTier::ALL {
                if aspect.resolution(tier) == (w, h) {
                    return (Some(aspect), tier);
                }
            }
        }
        let target_ratio = w as f64 / h as f64;
        let matched = Self::ALL
            .iter()
            .copied()
            .filter_map(|preset| {
                let (rw, rh) = preset.ratio_pair();
                let r = rw as f64 / rh as f64;
                let rel_err = ((target_ratio - r) / r).abs();
                (rel_err <= 0.032).then_some((preset, rel_err))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(p, _)| p);

        let short = w.min(h);
        let tier = if short <= 840 {
            ResolutionTier::P720
        } else if short <= 1260 {
            ResolutionTier::P1080
        } else if short <= 1800 {
            ResolutionTier::K2
        } else {
            ResolutionTier::K4
        };
        (matched, tier)
    }

    pub fn derive_for_width(self, width: u32) -> (u32, u32) {
        let (rw, rh) = self.ratio_pair();
        let w = round_even_dimension(width);
        let h = round_even_dimension((f64::from(w) * f64::from(rh) / f64::from(rw)).round() as u32);
        (w, h)
    }

    pub fn derive_for_height(self, height: u32) -> (u32, u32) {
        let (rw, rh) = self.ratio_pair();
        let h = round_even_dimension(height);
        let w = round_even_dimension((f64::from(h) * f64::from(rw) / f64::from(rh)).round() as u32);
        (w, h)
    }
}

pub fn scale_dimensions_for_tier(w: u32, h: u32, tier: ResolutionTier) -> (u32, u32) {
    if let (Some(aspect), _) = AspectPreset::infer(w, h) {
        return aspect.resolution(tier);
    }
    let short_target = f64::from(tier.short_edge());
    let cur_short = f64::from(w.min(h).max(1));
    let scale = short_target / cur_short;
    let nw = round_even_dimension((f64::from(w.max(1)) * scale).round() as u32);
    let nh = round_even_dimension((f64::from(h.max(1)) * scale).round() as u32);
    (nw, nh)
}

pub fn dimensions_for_ratio_pair(rw: u32, rh: u32, tier: ResolutionTier) -> Option<(u32, u32)> {
    if rw == 0 || rh == 0 {
        return None;
    }
    let short = f64::from(tier.short_edge());
    let (w, h) = if rw >= rh {
        let h = short;
        let w = h * f64::from(rw) / f64::from(rh);
        (w, h)
    } else {
        let w = short;
        let h = w * f64::from(rh) / f64::from(rw);
        (w, h)
    };
    Some((
        round_even_dimension(w.round() as u32),
        round_even_dimension(h.round() as u32),
    ))
}

pub fn aspect_display(w: u32, h: u32) -> String {
    let (aspect, _) = AspectPreset::infer(w, h);
    match aspect {
        Some(p) => p.label().to_string(),
        None => {
            let g = gcd(w.max(1), h.max(1));
            let rw = w.max(1) / g;
            let rh = h.max(1) / g;
            if rw <= 32 && rh <= 32 {
                format!("自定义 ({rw}:{rh})")
            } else {
                format!("自定义 ({:.2}:1)", w as f64 / h.max(1) as f64)
            }
        }
    }
}

pub fn resolution_display(w: u32, h: u32) -> String {
    let (aspect, tier) = AspectPreset::infer(w, h);
    if let Some(p) = aspect {
        if p.resolution(tier) == (w, h) {
            if p == AspectPreset::Ratio16x9 {
                return format!("{} ({w}x{h})", tier.tag());
            }
            return format!("{} · {} ({w}x{h})", tier.tag(), p.short_tag());
        }
        return format!("自定义 · {} ({w}x{h})", p.short_tag());
    }
    format!("自定义 ({w}x{h})")
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub background: Background,
    pub visual: Visual,
    #[serde(default)]
    pub percussion: Percussion,
    pub export: Export,
}

impl Config {
    /// Returns true if a note in the main MIDI should be hidden from the main piano roll.
    pub fn is_note_hidden_from_roll(&self, track: usize, channel: u8) -> bool {
        if self.general.ignore_percussion_ch10 && channel == 9 {
            return true;
        }
        if self.percussion.source == PercussionSource::Main && self.percussion.hide_mapped_in_roll {
            return self.percussion.shape_for_track(track) != DrumShape::Off;
        }
        false
    }

    pub fn is_track_ignored(&self, track: usize) -> bool {
        self.general.ignored_tracks.contains(&(track + 1))
    }

    pub fn set_track_ignored(&mut self, track: usize, ignored: bool) {
        let num = track + 1;
        if ignored {
            if !self.general.ignored_tracks.contains(&num) {
                self.general.ignored_tracks.push(num);
                self.general.ignored_tracks.sort_unstable();
            }
        } else {
            self.general.ignored_tracks.retain(|&n| n != num);
        }
    }

    /// Returns true if a track in the main MIDI is used for percussion so the top-right
    /// HUD omits pitched note logs and keeps only the indicator dot and `Track XX` label.
    pub fn is_track_percussion_hud(&self, is_ch10_only: bool, track: usize) -> bool {
        if self.percussion.source == PercussionSource::Main {
            match self.percussion.explicit_shape(track) {
                Some(DrumShape::Off) => return false,
                Some(_) => return true,
                None if is_ch10_only && self.percussion.auto_ch10 => return true,
                None => {}
            }
        }
        is_ch10_only && self.general.ignore_percussion_ch10
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    pub midi: PathBuf,
    pub audio: PathBuf,
    #[serde(default)]
    pub bpm: Option<f64>,
    pub title: String,
    pub artist: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    #[serde(default)]
    pub latin_font_path: PathBuf,
    pub font_path: PathBuf,
    pub bars_per_page: u32,
    pub ignore_percussion_ch10: bool,
    pub chord_window_ms: u32,
    #[serde(default)]
    pub ignored_tracks: Vec<usize>,
}

fn font_search_roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("fonts"), PathBuf::from("assets/fonts")];
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("fonts"));
        roots.push(dir.join("assets/fonts"));
    }
    for (variable, dir) in [
        ("WINDIR", "Fonts"),
        ("LOCALAPPDATA", "Microsoft/Windows/Fonts"),
        ("USERPROFILE", "AppData/Local/Microsoft/Windows/Fonts"),
        ("HOME", ".local/share/fonts"),
        ("HOME", "Library/Fonts"),
    ] {
        if let Some(base) = env::var_os(variable) {
            roots.push(PathBuf::from(base).join(dir));
        }
    }
    roots.extend(
        [
            "/usr/local/share/fonts",
            "/usr/share/fonts",
            "/Library/Fonts",
        ]
        .map(PathBuf::from),
    );
    roots
}

fn find_font_in_roots(subdirs: &[&str], stems: &[&str]) -> Option<PathBuf> {
    for root in font_search_roots() {
        for dir in std::iter::once(root.clone()).chain(subdirs.iter().map(|s| root.join(s))) {
            for stem in stems {
                for ext in ["ttf", "otf"] {
                    let font = dir.join(format!("{stem}.{ext}"));
                    if font.is_file() {
                        return Some(font.components().collect());
                    }
                }
            }
        }
    }
    None
}

impl General {
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() {
            self.midi.file_stem().and_then(|s| s.to_str()).unwrap_or("")
        } else {
            &self.title
        }
    }

    pub fn resolve_font(&self) -> Result<PathBuf> {
        if !self.font_path.as_os_str().is_empty() {
            ensure!(
                self.font_path.is_file(),
                "font file does not exist: {}",
                self.font_path.display()
            );
            return Ok(self.font_path.clone());
        }
        if let Some(found) = find_font_in_roots(
            &["MiSans", "truetype/misans"],
            &[
                "MiSans-Light",
                "MiSans-Regular",
                "MiSans-Normal",
                "MiSansVF",
                "MiSans VF",
                "MiSans",
            ],
        ) {
            return Ok(found);
        }
        if let Some(found) = find_font_in_roots(
            &["noto", "NotoSansCJK"],
            &[
                "NotoSansSC-Light",
                "NotoSansSC-Regular",
                "NotoSansJP-Light",
                "NotoSansJP-Regular",
                "NotoSansCJKsc-Regular",
                "simhei",
            ],
        ) {
            return Ok(found);
        }
        if let Some(found) = find_font_in_roots(
            &["dejavu", "liberation"],
            &[
                "segoeuil",
                "segoeui",
                "arial",
                "DejaVuSans",
                "LiberationSans-Regular",
            ],
        ) {
            return Ok(found);
        }
        bail!(
            "MiSans font not found. Place MiSans-Light.ttf in fonts/ or assets/fonts/ or pass --font <font.ttf|font.otf>"
        )
    }

    pub fn resolve_nunito_font(&self) -> Result<PathBuf> {
        if !self.latin_font_path.as_os_str().is_empty() {
            ensure!(
                self.latin_font_path.is_file(),
                "latin font file does not exist: {}",
                self.latin_font_path.display()
            );
            return Ok(self.latin_font_path.clone());
        }
        if let Some(found) = find_font_in_roots(
            &["Nunito", "truetype/nunito"],
            &[
                "Nunito-Light",
                "Nunito-Regular",
                "Nunito-Medium",
                "Nunito-SemiBold",
                "Nunito-Bold",
                "Nunito",
                "Nunito-VariableFont_wght",
            ],
        ) {
            return Ok(found);
        }
        if let Some(found) = find_font_in_roots(
            &["dejavu", "liberation"],
            &[
                "segoeuil",
                "segoeui",
                "arial",
                "DejaVuSans",
                "LiberationSans-Regular",
            ],
        ) {
            return Ok(found);
        }
        self.resolve_font()
    }

    pub fn resolve_nunito_extralight_font(&self) -> Result<PathBuf> {
        if !self.latin_font_path.as_os_str().is_empty() {
            return self.resolve_nunito_font();
        }
        if let Some(found) = find_font_in_roots(
            &["Nunito", "truetype/nunito"],
            &["Nunito-ExtraLight", "Nunito-Light", "Nunito-Regular"],
        ) {
            return Ok(found);
        }
        self.resolve_nunito_font()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Background {
    pub mode: BgMode,
    pub source: PathBuf,
    pub fit: Fit,
    pub solid_color: String,
    pub gradient_top: String,
    pub gradient_bottom: String,
    pub gradient_angle_deg: f32,
    pub blur_radius: f32,
    pub dim_opacity: f32,
    pub vignette_strength: f32,
    pub vignette_color: String,
    pub video_loop: bool,
    pub video_offset_sec: f64,
    pub video_playback_rate: f64,
}

fn default_note_emerge_speed() -> f32 {
    1.0
}

fn default_note_emerge_ease() -> f32 {
    2.6
}

fn default_note_emerge_snap() -> f32 {
    2.9
}

fn default_note_exit_shrink() -> f32 {
    1.0
}

fn default_note_vertical_spacing() -> f32 {
    1.0
}

/// Computes normalized note width factor `[0, 1]` from chronological progress `[0, 1]`
/// using `(1 - (1 - t)^ease_power)^(1 / snap)`, giving a unified snappy onset across
/// both early and late notes while aligning completion at page end.
pub fn emerge_curve(raw_progress: f32, speed: f32, ease_power: f32, snap: f32) -> f32 {
    let t = (raw_progress.max(0.0) * speed.max(1e-4)).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powf(ease_power.max(1e-4));
    ease.powf(1.0 / snap.max(1e-4))
}

/// Computes `(height_factor, shrink_x)` for unified page-end disappearance over normalized `exit_t` in `[0, 1]`:
/// bars thin smoothly toward 0 while contracting from left to right.
pub fn exit_curve(exit_t: f32, shrink_amount: f32) -> (f32, f32) {
    let t = exit_t.clamp(0.0, 1.0);
    let height_factor = (1.0 - t).powf(1.5);
    let shrink_x = t.powf(1.8) * shrink_amount.clamp(0.0, 1.0);
    (height_factor, shrink_x)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualPreset {
    pub name: &'static str,
    pub desc: &'static str,
    pub note_emerge_speed: f32,
    pub note_emerge_snap: f32,
    pub note_emerge_ease: f32,
    pub note_fade_beats: f32,
    pub note_exit_shrink: f32,
}

pub const VISUAL_PRESETS: &[VisualPreset] = &[
    VisualPreset {
        name: "均衡自然 (标准默认)",
        desc: "兼顾干脆响应与柔和收尾：触发瞬间快速弹出，随后平缓展开至版面结束，翻页 0.75 拍变细并从左向右收缩消失。",
        note_emerge_speed: 1.0,
        note_emerge_snap: 2.9,
        note_emerge_ease: 2.6,
        note_fade_beats: 0.75,
        note_exit_shrink: 1.0,
    },
    VisualPreset {
        name: "灵动利落 (高密度 / 高速)",
        desc: "适合密集音群与高 BPM 曲目：触发爆发更强且略提前展开到位，翻页 0.55 拍干脆变细收缩清除。",
        note_emerge_speed: 1.35,
        note_emerge_snap: 3.8,
        note_emerge_ease: 3.2,
        note_fade_beats: 0.55,
        note_exit_shrink: 1.0,
    },
    VisualPreset {
        name: "柔和舒展 (慢速 / 抒情)",
        desc: "适合钢琴独奏与抒情曲目：起步温和柔顺、线条随小节从容舒展，翻页 1.0 拍优雅变细并半幅右缩。",
        note_emerge_speed: 1.0,
        note_emerge_snap: 1.6,
        note_emerge_ease: 2.2,
        note_fade_beats: 1.0,
        note_exit_shrink: 0.5,
    },
    VisualPreset {
        name: "极简净收 (原地纯变细)",
        desc: "干净利落的几何观感：触发后线性缓出展开，翻页时音符水平位置不动、原地垂直变细收拢消失。",
        note_emerge_speed: 1.0,
        note_emerge_snap: 1.0,
        note_emerge_ease: 2.4,
        note_fade_beats: 0.75,
        note_exit_shrink: 0.0,
    },
];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Visual {
    pub bloom_intensity: f32,
    pub note_active_height: f32,
    #[serde(default = "default_note_vertical_spacing")]
    pub note_vertical_spacing: f32,
    pub note_fade_beats: f32,
    #[serde(default = "default_note_emerge_speed")]
    pub note_emerge_speed: f32,
    #[serde(default = "default_note_emerge_ease")]
    pub note_emerge_ease: f32,
    #[serde(default = "default_note_emerge_snap")]
    pub note_emerge_snap: f32,
    #[serde(default = "default_note_exit_shrink")]
    pub note_exit_shrink: f32,
    pub progress_bar_color: String,
    pub track_colors: Vec<String>,
    pub auto_track_colors: bool,
    #[serde(default)]
    pub material_style: MaterialStyle,
}

impl Visual {
    pub fn emerge_factor(&self, raw_progress: f32) -> f32 {
        emerge_curve(
            raw_progress,
            self.note_emerge_speed,
            self.note_emerge_ease,
            self.note_emerge_snap,
        )
    }

    pub fn exit_factors(&self, exit_t: f32) -> (f32, f32) {
        exit_curve(exit_t, self.note_exit_shrink)
    }

    pub fn matching_preset(&self) -> Option<usize> {
        let eq = |a: f32, b: f32| (a - b).abs() < 1e-3;
        VISUAL_PRESETS.iter().position(|p| {
            eq(self.note_emerge_speed, p.note_emerge_speed)
                && eq(self.note_emerge_snap, p.note_emerge_snap)
                && eq(self.note_emerge_ease, p.note_emerge_ease)
                && eq(self.note_fade_beats, p.note_fade_beats)
                && eq(self.note_exit_shrink, p.note_exit_shrink)
        })
    }

    pub fn apply_preset(&mut self, preset: &VisualPreset) {
        self.note_emerge_speed = preset.note_emerge_speed;
        self.note_emerge_snap = preset.note_emerge_snap;
        self.note_emerge_ease = preset.note_emerge_ease;
        self.note_fade_beats = preset.note_fade_beats;
        self.note_exit_shrink = preset.note_exit_shrink;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PercussionSource {
    #[default]
    Main,
    Separate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PercussionWidthMode {
    #[default]
    Rhythm,
    Note,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PercussionTriggerMode {
    #[default]
    Onset,
    Anticipate,
}

/// Resolved geometric height tier inside a beat slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DrumTier {
    Full,
    Tall,
    Mid,
    Slim,
}

impl DrumTier {
    /// Normalized `(center_y, height)` inside the percussion slot `[0.0 = top, 1.0 = bottom]`.
    pub const fn layout_norm(self) -> (f32, f32) {
        match self {
            Self::Full => (0.50, 1.00),
            Self::Tall => (0.50, 0.66),
            Self::Mid => (0.36, 0.38),
            Self::Slim => (0.11, 0.20),
        }
    }
}

/// Visual rectangle tier / mapping option bound to a MIDI track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum DrumShape {
    #[default]
    Off,
    Full,
    Tall,
    Mid,
    Slim,
    Auto,
}

impl DrumShape {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::Full,
        Self::Tall,
        Self::Mid,
        Self::Slim,
        Self::Auto,
    ];

    pub fn cycle(self, dir: i32) -> Self {
        let len = Self::ALL.len() as isize;
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0) as isize;
        let next = (idx + dir.signum() as isize).rem_euclid(len) as usize;
        Self::ALL[next]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Full => "全高大框 (Kick)",
            Self::Tall => "中高主框 (Snare)",
            Self::Mid => "扁平中框 (Hi-Hat)",
            Self::Slim => "顶部薄框 (Crash)",
            Self::Auto => "GM 自动分层",
        }
    }

    pub fn resolve_tier(self, pitch: u8) -> Option<DrumTier> {
        match self {
            Self::Off => None,
            Self::Full => Some(DrumTier::Full),
            Self::Tall => Some(DrumTier::Tall),
            Self::Mid => Some(DrumTier::Mid),
            Self::Slim => Some(DrumTier::Slim),
            Self::Auto => Some(gm_pitch_tier(pitch)),
        }
    }
}

fn gm_pitch_tier(pitch: u8) -> DrumTier {
    match pitch {
        // Bass drums & floor/low toms
        35 | 36 | 41 | 43 | 45 => DrumTier::Full,
        // Hi-hats & crisp shakers / triangles
        42 | 44 | 46 | 54 | 70 | 73..=81 => DrumTier::Mid,
        // Crash, ride, splash, china cymbals
        49 | 51 | 52 | 53 | 55 | 57 | 59 => DrumTier::Slim,
        // Snare, rimshot, hand clap, mid/high toms, hand percussion
        _ => DrumTier::Tall,
    }
}

fn default_true() -> bool {
    true
}

fn default_percussion_stroke_width() -> f32 {
    1.2
}

fn default_percussion_emerge_ms() -> f32 {
    130.0
}

fn default_percussion_exit_ms() -> f32 {
    130.0
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Percussion {
    pub source: PercussionSource,
    pub midi: PathBuf,
    #[serde(default = "default_true")]
    pub auto_ch10: bool,
    pub width_mode: PercussionWidthMode,
    pub trigger_mode: PercussionTriggerMode,
    #[serde(default = "default_true")]
    pub hide_mapped_in_roll: bool,
    #[serde(default = "default_percussion_stroke_width")]
    pub stroke_width: f32,
    #[serde(default = "default_percussion_emerge_ms")]
    pub emerge_ms: f32,
    #[serde(default = "default_percussion_exit_ms")]
    pub exit_ms: f32,
    #[serde(default)]
    pub ignored_tracks: Vec<usize>,
    #[serde(default)]
    pub track_shapes: BTreeMap<String, DrumShape>,
}

impl Default for Percussion {
    fn default() -> Self {
        Self {
            source: PercussionSource::Main,
            midi: PathBuf::new(),
            auto_ch10: true,
            width_mode: PercussionWidthMode::Rhythm,
            trigger_mode: PercussionTriggerMode::Onset,
            hide_mapped_in_roll: true,
            stroke_width: default_percussion_stroke_width(),
            emerge_ms: default_percussion_emerge_ms(),
            exit_ms: default_percussion_exit_ms(),
            ignored_tracks: Vec::new(),
            track_shapes: BTreeMap::new(),
        }
    }
}

fn fmt_one_based_track_key(track: usize, buf: &mut [u8; 20]) -> &str {
    let mut n = track.saturating_add(1);
    let mut pos = buf.len();
    while n > 0 {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    std::str::from_utf8(&buf[pos..]).expect("ascii digits")
}

impl Percussion {
    pub fn is_sep_track_ignored(&self, track: usize) -> bool {
        self.ignored_tracks.contains(&(track + 1))
    }

    pub fn set_sep_track_ignored(&mut self, track: usize, ignored: bool) {
        let num = track + 1;
        if ignored {
            if !self.ignored_tracks.contains(&num) {
                self.ignored_tracks.push(num);
                self.ignored_tracks.sort_unstable();
            }
        } else {
            self.ignored_tracks.retain(|&n| n != num);
        }
    }

    /// Looks up explicit 1-based track mapping (zero-based track index input) without heap allocation.
    pub fn explicit_shape(&self, track: usize) -> Option<DrumShape> {
        if self.track_shapes.is_empty() {
            return None;
        }
        let mut buf = [0u8; 20];
        let key = fmt_one_based_track_key(track, &mut buf);
        self.track_shapes.get(key).copied()
    }

    pub fn shape_for_track(&self, track: usize) -> DrumShape {
        self.explicit_shape(track).unwrap_or(DrumShape::Off)
    }

    /// Sets explicit track shape; clears key when set to `Off` unless keeping an explicit Ch10 suppression.
    pub fn set_track_shape(&mut self, track: usize, shape: DrumShape, suppress_ch10: bool) {
        let key = (track + 1).to_string();
        if shape == DrumShape::Off && !suppress_ch10 {
            self.track_shapes.remove(&key);
        } else {
            self.track_shapes.insert(key, shape);
        }
    }

    /// Resolves effective drum shape for a note event at `(track, channel)`.
    pub fn effective_shape(&self, track: usize, channel: u8) -> DrumShape {
        if let Some(explicit) = self.explicit_shape(track) {
            return explicit;
        }
        if self.auto_ch10 && channel == 9 {
            return DrumShape::Auto;
        }
        DrumShape::Off
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub output: PathBuf,
    pub dump_frame: Option<u64>,
}

#[derive(Args, Debug, Default)]
pub struct Overrides {
    #[arg(long)]
    pub midi: Option<PathBuf>,
    #[arg(long)]
    pub audio: Option<PathBuf>,
    /// Override playback and rendering tempo in BPM.
    #[arg(long)]
    pub bpm: Option<f64>,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long)]
    pub artist: Option<String>,
    #[arg(long)]
    pub width: Option<u32>,
    #[arg(long)]
    pub height: Option<u32>,
    /// Target output/preview aspect ratio preset (e.g. 16:9, 9:16, 3:4, 4:5, 1:1, 4:3, 16:10, 21:9).
    #[arg(long, value_enum)]
    pub aspect: Option<AspectPreset>,
    #[arg(long)]
    pub fps: Option<u32>,
    /// TTF/OTF override for Western/Latin HUD text (default: Nunito).
    #[arg(long = "latin-font")]
    pub latin_font_path: Option<PathBuf>,
    /// TTF/OTF override for Chinese/Japanese/CJK HUD text (default: MiSans).
    #[arg(long = "font", visible_alias = "cjk-font")]
    pub font_path: Option<PathBuf>,
    /// Number of bars/measures displayed per page (e.g. 1, 2, 4, 8; default: 2).
    #[arg(long = "bars-per-page", alias = "bars", value_name = "BARS")]
    pub bars_per_page: Option<u32>,
    #[arg(long, num_args=0..=1, default_missing_value="true", action=clap::ArgAction::Set)]
    pub ignore_percussion_ch10: Option<bool>,
    #[arg(long)]
    pub chord_window_ms: Option<u32>,
    /// Comma-separated 1-based main MIDI track numbers to discard from visualization.
    #[arg(long = "ignore-tracks", value_delimiter = ',')]
    pub ignored_tracks: Option<Vec<usize>>,
    /// Image or FFmpeg video file. Its extension selects the mode unless --bg-mode is given.
    #[arg(long = "bg")]
    pub source: Option<PathBuf>,
    #[arg(long = "bg-mode", value_enum)]
    pub mode: Option<BgMode>,
    #[arg(long = "bg-fit", value_enum)]
    pub fit: Option<Fit>,
    #[arg(long = "bg-solid-color")]
    pub solid_color: Option<String>,
    #[arg(long = "bg-gradient-top")]
    pub gradient_top: Option<String>,
    #[arg(long = "bg-gradient-bottom")]
    pub gradient_bottom: Option<String>,
    #[arg(long = "bg-gradient-angle", allow_negative_numbers = true)]
    pub gradient_angle_deg: Option<f32>,
    #[arg(long = "bg-blur")]
    pub blur_radius: Option<f32>,
    #[arg(long = "bg-dim")]
    pub dim_opacity: Option<f32>,
    #[arg(long = "bg-vignette")]
    pub vignette_strength: Option<f32>,
    #[arg(long = "bg-vignette-color")]
    pub vignette_color: Option<String>,
    #[arg(long = "bg-loop", num_args=0..=1, default_missing_value="true", action=clap::ArgAction::Set)]
    pub video_loop: Option<bool>,
    #[arg(long = "bg-offset", allow_negative_numbers = true)]
    pub video_offset_sec: Option<f64>,
    #[arg(long = "bg-playback-rate")]
    pub video_playback_rate: Option<f64>,
    #[arg(long)]
    pub bloom_intensity: Option<f32>,
    #[arg(long)]
    pub note_active_height: Option<f32>,
    #[arg(long)]
    pub note_vertical_spacing: Option<f32>,
    #[arg(long)]
    pub note_fade_beats: Option<f32>,
    #[arg(long)]
    pub note_emerge_speed: Option<f32>,
    #[arg(long)]
    pub note_emerge_ease: Option<f32>,
    #[arg(long)]
    pub note_emerge_snap: Option<f32>,
    #[arg(long)]
    pub note_exit_shrink: Option<f32>,
    #[arg(long)]
    pub progress_bar_color: Option<String>,
    #[arg(long, value_delimiter = ',')]
    pub track_colors: Option<Vec<String>>,
    #[arg(long, num_args=0..=1, default_missing_value="true", action=clap::ArgAction::Set)]
    pub auto_track_colors: Option<bool>,
    #[arg(long, value_enum)]
    pub material_style: Option<MaterialStyle>,
    #[arg(long, value_enum)]
    pub percussion_source: Option<PercussionSource>,
    #[arg(long)]
    pub percussion_midi: Option<PathBuf>,
}

fn overlay(base: &mut toml::Value, patch: toml::Value) {
    match (base, patch) {
        (toml::Value::Table(base), toml::Value::Table(patch)) => {
            for (key, value) in patch {
                if let Some(old) = base.get_mut(&key) {
                    overlay(old, value);
                } else {
                    base.insert(key, value);
                }
            }
        }
        (base, value) => *base = value,
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn infer_bg(path: &Path) -> Result<BgMode> {
    if path.as_os_str().is_empty() {
        return Ok(BgMode::Gradient);
    }
    match extension(path).as_str() {
        "jpg" | "jpeg" | "png" | "webp" => Ok(BgMode::Image),
        "mp4" | "m4v" | "mkv" | "webm" | "mov" | "gif" | "avi" | "flv" | "wmv" | "ts" | "mts"
        | "m2ts" | "mpeg" | "mpg" | "ogv" | "mxf" | "vob" | "apng" => Ok(BgMode::Video),
        _ => bail!(
            "specify --bg-mode image or video for the unrecognized background extension in {}",
            path.display()
        ),
    }
}

// Default values live in the annotated template. An absent flag leaves the merged value intact.
macro_rules! apply_flags {
    ($target:expr, $cli:ident, $($name:ident),+ $(,)?) => {
        $(if let Some(v) = $cli.$name { $target.$name = v; })+
    }
}

impl Config {
    pub fn load(explicit: Option<&Path>, cli: Overrides) -> Result<Self> {
        let implicit = Path::new("config.toml");
        let file = explicit.or_else(|| implicit.is_file().then_some(implicit));
        if let Some(file) = file {
            let contents = fs::read_to_string(file)
                .with_context(|| format!("read config {}", file.display()))?;
            Self::from_toml(&contents, file.parent().unwrap_or(Path::new("")), cli)
                .with_context(|| format!("config {}", file.display()))
        } else {
            Self::from_toml("", Path::new(""), cli)
        }
    }

    pub fn from_toml(input: &str, dir: &Path, cli: Overrides) -> Result<Self> {
        let mut base: toml::Value = toml::from_str(DEFAULT_TOML)?;
        let mut patch: toml::Value =
            toml::from_str(input.trim_start_matches('\u{feff}')).context("invalid TOML")?;
        // Silently drop removed legacy animation field so existing config.toml files keep loading.
        if let Some(visual) = patch.get_mut("visual").and_then(toml::Value::as_table_mut) {
            visual.remove("note_decay_height");
        }
        let file_mode = patch
            .get("background")
            .and_then(|s| s.get("mode"))
            .is_some();
        overlay(&mut base, patch);
        let mut cfg: Self = base.try_into().context("invalid configuration field")?;
        for path in [
            &mut cfg.general.midi,
            &mut cfg.general.audio,
            &mut cfg.general.latin_font_path,
            &mut cfg.general.font_path,
            &mut cfg.background.source,
            &mut cfg.percussion.midi,
            &mut cfg.export.output,
        ] {
            if !path.as_os_str().is_empty() && path.is_relative() {
                *path = dir.join(&*path);
            }
        }
        // A command-line source can replace a different file mode from the config.
        cfg.background.mode = match (cli.mode, cli.source.as_deref()) {
            (Some(mode), _) => mode,
            (None, Some(source)) => infer_bg(source)?,
            (None, None) if !file_mode => infer_bg(&cfg.background.source)?,
            _ => cfg.background.mode,
        };
        apply_flags!(
            cfg.general,
            cli,
            midi,
            audio,
            title,
            artist,
            width,
            height,
            fps,
            latin_font_path,
            font_path,
            bars_per_page,
            ignore_percussion_ch10,
            chord_window_ms
        );
        if let Some(aspect) = cli.aspect {
            let (nw, nh) = match (cli.width, cli.height) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => aspect.derive_for_width(w),
                (None, Some(h)) => aspect.derive_for_height(h),
                (None, None) => {
                    let (_, tier) = AspectPreset::infer(cfg.general.width, cfg.general.height);
                    aspect.resolution(tier)
                }
            };
            cfg.general.width = nw;
            cfg.general.height = nh;
        }
        if let Some(bpm) = cli.bpm {
            cfg.general.bpm = Some(bpm);
        }
        apply_flags!(
            cfg.background,
            cli,
            source,
            fit,
            solid_color,
            gradient_top,
            gradient_bottom,
            gradient_angle_deg,
            blur_radius,
            dim_opacity,
            vignette_strength,
            vignette_color,
            video_loop,
            video_offset_sec,
            video_playback_rate
        );
        let explicit_track_colors = cli.track_colors.is_some();
        let explicit_auto_colors = cli.auto_track_colors.is_some();
        apply_flags!(
            cfg.visual,
            cli,
            bloom_intensity,
            note_active_height,
            note_vertical_spacing,
            note_fade_beats,
            note_emerge_speed,
            note_emerge_ease,
            note_emerge_snap,
            note_exit_shrink,
            progress_bar_color,
            track_colors,
            auto_track_colors,
            material_style
        );
        if explicit_track_colors && !explicit_auto_colors {
            cfg.visual.auto_track_colors = false;
        }
        if let Some(src) = cli.percussion_source {
            cfg.percussion.source = src;
        }
        if let Some(midi) = cli.percussion_midi {
            cfg.percussion.midi = midi;
        }
        if let Some(tracks) = cli.ignored_tracks {
            cfg.general.ignored_tracks = tracks;
        }
        cfg.general.ignored_tracks.sort_unstable();
        cfg.general.ignored_tracks.dedup();
        cfg.percussion.ignored_tracks.sort_unstable();
        cfg.percussion.ignored_tracks.dedup();
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        let g = &self.general;
        let bg = &self.background;
        let v = &self.visual;
        ensure!(
            g.width > 0 && g.height > 0 && g.fps > 0 && g.bars_per_page > 0,
            "width, height, fps and bars_per_page must be positive"
        );
        ensure!(
            g.ignored_tracks.iter().all(|&t| t >= 1)
                && self.percussion.ignored_tracks.iter().all(|&t| t >= 1),
            "ignored track numbers are 1-based and must be >= 1"
        );
        ensure!(
            g.latin_font_path.as_os_str().is_empty()
                || matches!(extension(&g.latin_font_path).as_str(), "ttf" | "otf"),
            "latin_font_path must be a .ttf or .otf file"
        );
        ensure!(
            g.font_path.as_os_str().is_empty()
                || matches!(extension(&g.font_path).as_str(), "ttf" | "otf"),
            "font_path must be a .ttf or .otf file"
        );
        ensure!(
            !matches!(bg.mode, BgMode::Image | BgMode::Video) || !bg.source.as_os_str().is_empty(),
            "image/video mode requires --bg or background.source"
        );
        ensure!(
            (0.0..=1.0).contains(&bg.dim_opacity) && (0.0..=1.0).contains(&bg.vignette_strength),
            "dim_opacity and vignette_strength must be in [0,1]"
        );
        ensure!(
            bg.blur_radius.is_finite()
                && bg.blur_radius >= 0.0
                && bg.gradient_angle_deg.is_finite(),
            "blur_radius must be nonnegative and gradient_angle_deg must be finite"
        );
        ensure!(
            bg.video_playback_rate.is_finite()
                && bg.video_playback_rate > 0.0
                && bg.video_offset_sec.is_finite(),
            "video_playback_rate must be positive and video_offset_sec must be finite"
        );
        ensure!(
            v.bloom_intensity.is_finite() && v.bloom_intensity >= 0.0,
            "bloom_intensity must be nonnegative"
        );
        ensure!(
            v.note_active_height.is_finite()
                && v.note_active_height > 0.0
                && v.note_vertical_spacing.is_finite()
                && v.note_vertical_spacing > 0.0
                && v.note_fade_beats.is_finite()
                && v.note_fade_beats >= 0.0
                && v.note_emerge_speed.is_finite()
                && v.note_emerge_speed > 0.0
                && v.note_emerge_ease.is_finite()
                && v.note_emerge_ease > 0.0
                && v.note_emerge_snap.is_finite()
                && v.note_emerge_snap > 0.0
                && v.note_exit_shrink.is_finite()
                && (0.0..=1.0).contains(&v.note_exit_shrink),
            "invalid note height, fade length, emergence, or exit parameters"
        );
        ensure!(
            !v.track_colors.is_empty(),
            "track_colors must contain at least one color"
        );
        let p = &self.percussion;
        ensure!(
            p.stroke_width.is_finite()
                && p.stroke_width > 0.0
                && p.emerge_ms.is_finite()
                && p.emerge_ms >= 0.0
                && p.exit_ms.is_finite()
                && p.exit_ms >= 0.0,
            "invalid percussion stroke_width or animation durations"
        );
        for key in p.track_shapes.keys() {
            ensure!(
                key.parse::<usize>().is_ok_and(|n| n >= 1),
                "invalid percussion track key {key:?} (expected 1-based track index like \"9\")"
            );
        }
        for color in [
            &bg.solid_color,
            &bg.gradient_top,
            &bg.gradient_bottom,
            &bg.vignette_color,
            &v.progress_bar_color,
        ]
        .into_iter()
        .chain(&v.track_colors)
        {
            ensure!(
                color
                    .strip_prefix('#')
                    .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit())),
                "invalid color {color:?} (expected #RRGGBB)"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(src: &str, cli: Overrides) -> Result<Config> {
        Config::from_toml(src, Path::new("project"), cli)
    }

    #[test]
    fn template_is_the_complete_default_configuration() {
        let cfg = build(DEFAULT_TOML, Overrides::default()).unwrap();
        assert_eq!(
            (cfg.general.width, cfg.general.height, cfg.general.fps),
            (1920, 1080, 60)
        );
        assert_eq!(
            (cfg.general.bars_per_page, cfg.general.chord_window_ms),
            (2, 100)
        );
        assert_eq!(cfg.background.mode, BgMode::Gradient);
        assert_eq!(cfg.visual.track_colors.len(), 6);
        assert!(cfg.visual.auto_track_colors);
        assert_eq!(cfg.visual.material_style, MaterialStyle::TonalSpot);
        assert_eq!(cfg.visual.note_emerge_speed, 1.0);
        assert!((cfg.visual.note_emerge_ease - 2.6).abs() < 1e-6);
        assert!((cfg.visual.note_emerge_snap - 2.9).abs() < 1e-6);
        assert!((cfg.visual.note_fade_beats - 0.75).abs() < 1e-6);
        assert!((cfg.visual.note_exit_shrink - 1.0).abs() < 1e-6);
        assert!((cfg.visual.note_vertical_spacing - 1.0).abs() < 1e-6);
        assert_eq!(cfg.visual.matching_preset(), Some(0));
        assert_eq!(emerge_curve(0.0, 1.0, 2.6, 2.9), 0.0);
        assert_eq!(emerge_curve(1.0, 1.0, 2.6, 2.9), 1.0);
        assert!((emerge_curve(0.25, 2.0, 1.0, 1.0) - 0.5).abs() < 1e-6);
        assert_eq!(emerge_curve(0.6, 2.0, 2.6, 2.9), 1.0);
        assert!(emerge_curve(0.03, 1.0, 2.6, 2.9) > 0.35);
        assert_eq!(exit_curve(0.0, 1.0), (1.0, 0.0));
        assert_eq!(exit_curve(1.0, 1.0), (0.0, 1.0));
        assert_eq!(exit_curve(1.0, 0.0), (0.0, 0.0));
        let (h_mid, s_mid) = exit_curve(0.5, 1.0);
        assert!(h_mid > 0.30 && h_mid < 0.40 && s_mid > 0.25 && s_mid < 0.35);
        assert_eq!(DEFAULT_FONT_FAMILY, "MiSans");

        let mut custom = cfg.visual.clone();
        for (i, preset) in VISUAL_PRESETS.iter().enumerate() {
            custom.apply_preset(preset);
            assert_eq!(custom.matching_preset(), Some(i));
        }

        // Legacy note_decay_height in old config.toml files is silently ignored.
        let legacy = build("[visual]\nnote_decay_height = 1.8", Overrides::default()).unwrap();
        assert!((legacy.visual.note_emerge_snap - 2.9).abs() < 1e-6);
        assert!((legacy.visual.note_vertical_spacing - 1.0).abs() < 1e-6);

        // Default percussion settings & explicit track mapping + roll hiding
        assert_eq!(cfg.percussion.source, PercussionSource::Main);
        assert!(cfg.percussion.auto_ch10);
        assert!(cfg.percussion.hide_mapped_in_roll);
        assert_eq!(DrumShape::Auto.resolve_tier(36), Some(DrumTier::Full));
        assert_eq!(DrumShape::Auto.resolve_tier(38), Some(DrumTier::Tall));
        assert_eq!(DrumShape::Auto.resolve_tier(42), Some(DrumTier::Mid));
        assert_eq!(DrumShape::Auto.resolve_tier(49), Some(DrumTier::Slim));

        let perc_cfg = build(
            "[percussion]\nsource = \"separate\"\nmidi = \"drums.mid\"\n[percussion.track_shapes]\n\"9\" = \"full\"\n\"10\" = \"mid\"\n",
            Overrides::default(),
        )
        .unwrap();
        assert_eq!(perc_cfg.percussion.source, PercussionSource::Separate);
        assert_eq!(perc_cfg.percussion.midi, Path::new("project/drums.mid"));
        assert_eq!(perc_cfg.percussion.shape_for_track(8), DrumShape::Full);
        assert_eq!(perc_cfg.percussion.shape_for_track(9), DrumShape::Mid);
        assert!(!perc_cfg.is_note_hidden_from_roll(8, 0)); // Separate mode does not hide main tracks

        let mut main_perc = perc_cfg.clone();
        main_perc.percussion.source = PercussionSource::Main;
        assert!(main_perc.is_note_hidden_from_roll(8, 0));
        assert!(main_perc.is_track_percussion_hud(false, 8));
        assert!(!main_perc.is_track_percussion_hud(false, 0));
        assert!(main_perc.is_track_percussion_hud(true, 0));
        main_perc.percussion.hide_mapped_in_roll = false;
        assert!(!main_perc.is_note_hidden_from_roll(8, 0));
        assert!(main_perc.is_track_percussion_hud(false, 8));
        assert!(main_perc.is_note_hidden_from_roll(0, 9));
        assert!(!perc_cfg.is_track_percussion_hud(false, 8));
        assert!(perc_cfg.is_track_percussion_hud(true, 9));
    }

    #[test]
    fn cli_overrides_file_and_paths_keep_their_own_base() {
        let src = r###"
            [general]
            width = 800
            height = 600
            midi = "media/song.mid"
            font_path = "fonts/Light.ttf"
            [background]
            mode = "image"
            source = "old.jpg"
            video_loop = true
            [visual]
            track_colors = ["#111111"]
            [export]
            output = "out.mp4"
            dump_frame = 0
        "###;
        let cfg = build(
            src,
            Overrides {
                width: Some(1280),
                source: Some("BGA.WeBM".into()),
                video_loop: Some(false),
                font_path: Some("MiSans.otf".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((cfg.general.width, cfg.general.height), (1280, 600));
        assert_eq!(cfg.general.midi, Path::new("project/media/song.mid"));
        assert_eq!(cfg.general.display_title(), "song");
        assert_eq!(cfg.general.font_path, Path::new("MiSans.otf"));
        assert_eq!(cfg.background.source, Path::new("BGA.WeBM"));
        assert_eq!(cfg.background.mode, BgMode::Video);
        assert!(!cfg.background.video_loop);
        assert_eq!(cfg.export.output, Path::new("project/out.mp4"));
        assert_eq!(cfg.export.dump_frame, Some(0));
        assert_eq!(cfg.visual.track_colors, ["#111111"]);

        // CLI --track-colors overrides auto_track_colors unless explicitly kept true.
        let manual_cli = build(
            "",
            Overrides {
                track_colors: Some(vec!["#123456".into(), "#654321".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!manual_cli.visual.auto_track_colors);
        assert_eq!(manual_cli.visual.track_colors, ["#123456", "#654321"]);
    }

    #[test]
    fn inference_respects_explicit_mode_and_animated_gifs() {
        for ext in ["JpEg", "PNG", "webP"] {
            assert_eq!(
                infer_bg(Path::new(&format!("a.{ext}"))).unwrap(),
                BgMode::Image
            );
        }
        for ext in ["gif", "MKV", "Mp4", "webm", "mov"] {
            assert_eq!(
                infer_bg(Path::new(&format!("a.{ext}"))).unwrap(),
                BgMode::Video
            );
        }
        let cfg = build("[background]\nsource='cover.JPG'", Overrides::default()).unwrap();
        assert_eq!(cfg.background.mode, BgMode::Image);
        assert_eq!(cfg.background.source, Path::new("project/cover.JPG"));
        let flags = Overrides {
            source: Some("stream.data".into()),
            mode: Some(BgMode::Video),
            ..Default::default()
        };
        assert_eq!(build("", flags).unwrap().background.mode, BgMode::Video);
        assert!(build("[background]\nsource='stream.data'", Overrides::default()).is_err());
        assert_eq!(
            build("[background]\nmode='solid'", Overrides::default())
                .unwrap()
                .background
                .mode,
            BgMode::Solid
        );
    }

    #[test]
    fn invalid_values_and_unknown_fields_report_errors() {
        for input in [
            "[general]\nfps=0",
            "[general]\nbar_per_page=2",
            "[background]\nmode='video'",
            "[background]\ndim_opacity=1.1",
            "[background]\nvideo_playback_rate=nan",
            "[visual]\ntrack_colors=[]",
            "[visual]\ntrack_colors=['#12345x']",
            "[visual]\nnote_emerge_speed=0",
            "[visual]\nnote_emerge_speed=-1.0",
            "[visual]\nnote_emerge_ease=0",
            "[visual]\nnote_emerge_ease=nan",
            "[visual]\nnote_emerge_snap=0",
            "[visual]\nnote_emerge_snap=nan",
            "[visual]\nnote_exit_shrink=-0.1",
            "[visual]\nnote_exit_shrink=1.2",
            "[visual]\nnote_vertical_spacing=0",
            "[visual]\nnote_vertical_spacing=-0.5",
            "[visual]\nnote_vertical_spacing=nan",
            "[percussion]\nstroke_width=0",
            "[percussion]\nemerge_ms=-10",
            "[percussion.track_shapes]\n\"0\"=\"full\"",
            "[percussion.track_shapes]\n\"abc\"=\"full\"",
            "[general]\nfont_path='font.jpg'",
            "[general]\nlatin_font_path='bad.png'",
        ] {
            assert!(build(input, Overrides::default()).is_err(), "{input}");
        }
        assert!(build("\u{feff}[general]\nfps=24", Overrides::default()).is_ok());
    }

    #[test]
    fn aspect_presets_are_even_and_respect_cli_override_precedence() {
        for &aspect in AspectPreset::ALL {
            for &tier in ResolutionTier::ALL {
                let (w, h) = aspect.resolution(tier);
                assert!(w >= 720 && h >= 720, "{aspect:?} {tier:?} => {w}x{h}");
                assert_eq!(w % 2, 0, "width must be even for yuv420p: {w}x{h}");
                assert_eq!(h % 2, 0, "height must be even for yuv420p: {w}x{h}");
                let (inferred, inferred_tier) = AspectPreset::infer(w, h);
                assert_eq!(inferred, Some(aspect));
                assert_eq!(inferred_tier, tier);
            }
        }

        let portrait = build(
            "",
            Overrides {
                aspect: Some(AspectPreset::Ratio9x16),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((portrait.general.width, portrait.general.height), (1080, 1920));

        let ultrawide_2k = build(
            "[general]\nwidth = 2560\nheight = 1440",
            Overrides {
                aspect: Some(AspectPreset::Ratio21x9),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            (ultrawide_2k.general.width, ultrawide_2k.general.height),
            (3440, 1440)
        );

        let square_by_width = build(
            "",
            Overrides {
                aspect: Some(AspectPreset::Ratio1x1),
                width: Some(1200),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            (square_by_width.general.width, square_by_width.general.height),
            (1200, 1200)
        );
        let custom_latin = build(
            "[general]\nlatin_font_path='fonts/CustomLatin.ttf'",
            Overrides {
                latin_font_path: Some("Inter-Light.otf".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(custom_latin.general.latin_font_path, Path::new("Inter-Light.otf"));
        let err_missing_latin = custom_latin.general.resolve_nunito_font().unwrap_err();
        assert!(err_missing_latin.to_string().contains("Inter-Light.otf"));
    }
}
