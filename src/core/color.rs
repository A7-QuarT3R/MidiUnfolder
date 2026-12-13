use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// Material Design 3 inspired dynamic scheme variants tailored for dark-canvas piano rolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum MaterialStyle {
    #[default]
    TonalSpot,
    Vibrant,
    Expressive,
    Content,
    Monochrome,
}

impl MaterialStyle {
    pub const ALL: &'static [Self] = &[
        Self::TonalSpot,
        Self::Vibrant,
        Self::Expressive,
        Self::Content,
        Self::Monochrome,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    pub fn cycle(self, dir: i32) -> Self {
        let len = Self::ALL.len() as isize;
        let next = (self.index() as isize + dir.signum() as isize).rem_euclid(len) as usize;
        Self::ALL[next]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TonalSpot => "柔和同色 (Tonal Spot)",
            Self::Vibrant => "鲜明对比 (Vibrant)",
            Self::Expressive => "表现张力 (Expressive)",
            Self::Content => "原生忠实 (Content)",
            Self::Monochrome => "极简素雅 (Monochrome)",
        }
    }

    pub const fn desc(self) -> &'static str {
        match self {
            Self::TonalSpot => "Material 3 默认和谐方案：围绕背景主色相生成柔和统一、层次清晰的低对比过渡色。",
            Self::Vibrant => "高饱和多轨区分：增强主次色相彩度并拉大互补角，兼顾多轨辨识度与暗底舒适度。",
            Self::Expressive => "大跨度表现张力：引入约 120°/210° 跨色域辅助色相，碰撞出灵动丰富的艺术配色。",
            Self::Content => "忠实还原背景本色：尽可能保留画面中提取到的多组主要色彩，直接转化为亮阶可辨音轨色。",
            Self::Monochrome => "单色阶素雅版式：保留极微弱的背景主色相倾向，呈现代替缤纷色的冷静灰白梯阶。",
        }
    }
}

/// Parses `#RRGGBB` or `RRGGBB` into `[r, g, b]`.
pub fn parse_hex_rgb(s: &str) -> Option<[u8; 3]> {
    let trimmed = s.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

pub fn format_hex_rgb([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Normalizes `#RRGGBB` or `RRGGBB` into canonical uppercase `#RRGGBB`.
pub fn normalize_hex_rgb(s: &str) -> Option<String> {
    parse_hex_rgb(s).map(format_hex_rgb)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn oklch_to_linear_rgb(l: f32, c: f32, h_deg: f32) -> [f32; 3] {
    let h_rad = h_deg.to_radians();
    let a = c * h_rad.cos();
    let b = c * h_rad.sin();

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ]
}

fn in_srgb_gamut(rgb: [f32; 3]) -> bool {
    rgb.iter()
        .all(|&v| v.is_finite() && (-1e-4..=1.0001).contains(&v))
}

pub fn srgb_to_oklch([r, g, b]: [u8; 3]) -> Oklch {
    let lr = srgb_to_linear(f32::from(r) / 255.0);
    let lg = srgb_to_linear(f32::from(g) / 255.0);
    let lb = srgb_to_linear(f32::from(b) / 255.0);

    let l = (0.412_221_47 * lr + 0.536_332_55 * lg + 0.051_445_995 * lb).cbrt();
    let m = (0.211_903_5 * lr + 0.680_699_5 * lg + 0.107_396_96 * lb).cbrt();
    let s = (0.088_302_46 * lr + 0.281_718_85 * lg + 0.629_978_7 * lb).cbrt();

    let okl = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let oka = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let okb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;

    let c = (oka * oka + okb * okb).sqrt();
    let h = if c < 1e-5 {
        0.0
    } else {
        okb.atan2(oka).to_degrees().rem_euclid(360.0)
    };
    Oklch { l: okl, c, h }
}

/// Converts OKLCH back to `[u8; 3]` sRGB, gently scaling chroma down at fixed `(l, h)` when
/// exceeding sRGB gamut boundaries so perceptual lightness and hue remain intact.
pub fn oklch_to_srgb(color: Oklch) -> [u8; 3] {
    let l = color.l.clamp(0.0, 1.0);
    let target_c = color.c.max(0.0);
    let h = color.h.rem_euclid(360.0);

    let mut rgb = oklch_to_linear_rgb(l, target_c, h);
    if !in_srgb_gamut(rgb) {
        let mut lo = 0.0f32;
        let mut hi = target_c;
        for _ in 0..14 {
            let mid = (lo + hi) * 0.5;
            if in_srgb_gamut(oklch_to_linear_rgb(l, mid, h)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        rgb = oklch_to_linear_rgb(l, lo, h);
    }
    [
        (linear_to_srgb(rgb[0]) * 255.0).round().clamp(0.0, 255.0) as u8,
        (linear_to_srgb(rgb[1]) * 255.0).round().clamp(0.0, 255.0) as u8,
        (linear_to_srgb(rgb[2]) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Adjusts a `#RRGGBB` color's perceptual OKLCH lightness cleanly for fine-tuning in TUI.
pub fn nudge_hex_lightness(hex: &str, delta_l: f32) -> Option<String> {
    let rgb = parse_hex_rgb(hex)?;
    let mut lch = srgb_to_oklch(rgb);
    lch.l = (lch.l + delta_l).clamp(0.28, 0.98);
    Some(format_hex_rgb(oklch_to_srgb(lch)))
}

pub fn oklch_summary(hex: &str) -> String {
    let Some(rgb) = parse_hex_rgb(hex) else {
        return String::new();
    };
    let lch = srgb_to_oklch(rgb);
    if lch.c < 0.012 {
        format!("中性 · L {:>2.0}%", lch.l * 100.0)
    } else {
        format!("H {:>3.0}° · L {:>2.0}%", lch.h, lch.l * 100.0)
    }
}

fn hue_distance_deg(a: f32, b: f32) -> f32 {
    let d = (a - b).abs() % 360.0;
    d.min(360.0 - d)
}

fn generate_palette(seeds: &[Oklch], is_grayscale: bool, style: MaterialStyle) -> [String; 6] {
    let s0 = seeds.first().copied().unwrap_or(Oklch {
        l: 0.72,
        c: 0.09,
        h: 345.0,
    });
    let s1 = seeds.get(1).copied().unwrap_or(Oklch {
        l: s0.l,
        c: s0.c,
        h: (s0.h + 45.0) % 360.0,
    });
    let s2 = seeds.get(2).copied().unwrap_or(Oklch {
        l: s0.l,
        c: s0.c,
        h: (s0.h + 125.0) % 360.0,
    });

    let c_soft = if is_grayscale {
        0.014
    } else {
        s0.c.clamp(0.055, 0.115)
    };
    let c_rich = if is_grayscale {
        0.020
    } else {
        s0.c.max(0.110).clamp(0.110, 0.165)
    };
    let h0 = s0.h;
    let h1 = if is_grayscale || hue_distance_deg(s1.h, h0) < 22.0 {
        (h0 + 48.0) % 360.0
    } else {
        s1.h
    };
    let h2 = if is_grayscale || hue_distance_deg(s2.h, h0) < 22.0 {
        (h0 + 128.0) % 360.0
    } else {
        s2.h
    };

    let tones: [Oklch; 6] = match style {
        MaterialStyle::TonalSpot => [
            Oklch { l: 0.90, c: c_soft * 0.70, h: h0 },
            Oklch { l: 0.83, c: c_soft * 1.05, h: h0 },
            Oklch { l: 0.86, c: c_soft * 0.65, h: (h0 + 20.0) % 360.0 },
            Oklch { l: 0.81, c: c_soft * 0.92, h: (h0 + 56.0) % 360.0 },
            Oklch { l: 0.75, c: c_soft * 0.72, h: (h0 + 340.0) % 360.0 },
            Oklch { l: 0.93, c: c_soft * 0.34, h: (h0 + 10.0) % 360.0 },
        ],
        MaterialStyle::Vibrant => [
            Oklch { l: 0.88, c: c_rich * 0.88, h: h0 },
            Oklch { l: 0.82, c: c_rich * 1.04, h: h1 },
            Oklch { l: 0.85, c: c_rich * 0.95, h: h2 },
            Oklch { l: 0.78, c: c_rich * 0.96, h: (h0 + 322.0) % 360.0 },
            Oklch { l: 0.91, c: c_rich * 0.68, h: (h1 + 20.0) % 360.0 },
            Oklch { l: 0.76, c: c_rich * 0.90, h: (h2 + 32.0) % 360.0 },
        ],
        MaterialStyle::Expressive => [
            Oklch { l: 0.89, c: c_rich * 0.84, h: h0 },
            Oklch { l: 0.82, c: c_rich * 1.02, h: (h0 + 120.0) % 360.0 },
            Oklch { l: 0.85, c: c_rich * 0.94, h: (h0 + 210.0) % 360.0 },
            Oklch { l: 0.79, c: c_rich * 0.92, h: (h0 + 42.0) % 360.0 },
            Oklch { l: 0.87, c: c_rich * 0.76, h: (h0 + 300.0) % 360.0 },
            Oklch { l: 0.75, c: c_rich * 0.88, h: (h0 + 165.0) % 360.0 },
        ],
        MaterialStyle::Content => {
            let c1 = if is_grayscale { 0.015 } else { s1.c.clamp(0.055, 0.155) };
            let c2 = if is_grayscale { 0.015 } else { s2.c.clamp(0.055, 0.155) };
            let c0 = if is_grayscale { 0.015 } else { s0.c.clamp(0.060, 0.155) };
            [
                Oklch { l: 0.90, c: c0 * 0.78, h: s0.h },
                Oklch { l: 0.82, c: c0 * 1.02, h: s0.h },
                Oklch { l: 0.86, c: c1 * 0.88, h: h1 },
                Oklch { l: 0.78, c: c1 * 0.96, h: h1 },
                Oklch { l: 0.84, c: c2 * 0.92, h: h2 },
                Oklch { l: 0.93, c: c0 * 0.42, h: s0.h },
            ]
        }
        MaterialStyle::Monochrome => {
            let c_mono = if is_grayscale { 0.002 } else { s0.c.min(0.022) };
            [
                Oklch { l: 0.95, c: c_mono * 0.4, h: h0 },
                Oklch { l: 0.88, c: c_mono * 0.8, h: h0 },
                Oklch { l: 0.81, c: c_mono, h: h0 },
                Oklch { l: 0.74, c: c_mono * 1.1, h: h0 },
                Oklch { l: 0.91, c: c_mono * 0.6, h: h0 },
                Oklch { l: 0.68, c: c_mono * 0.9, h: h0 },
            ]
        }
    };

    std::array::from_fn(|i| format_hex_rgb(oklch_to_srgb(tones[i])))
}

/// Extracts a 6-color Material palette from raw RGBA8 pixel bytes (`len % 4 == 0`).
pub fn extract_material_from_rgba(rgba: &[u8], style: MaterialStyle) -> [String; 6] {
    let mut bins = [[0u32; 4]; 4096];
    let mut total_pixels = 0u64;
    let mut lum_sum = 0.0f64;

    // Sample cleanly without scanning absurd pixel counts if full-resolution video frames arrive.
    let pixel_count = rgba.len() / 4;
    let stride = (pixel_count / 12_000).max(1);
    for &[r, g, b, a] in rgba.as_chunks::<4>().0.iter().step_by(stride) {
        if a < 64 {
            continue;
        }
        total_pixels += 1;
        lum_sum += (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)) / 255.0;
        let key = ((r as usize >> 4) << 8) | ((g as usize >> 4) << 4) | (b as usize >> 4);
        let bin = &mut bins[key];
        bin[0] += 1;
        bin[1] += u32::from(r);
        bin[2] += u32::from(g);
        bin[3] += u32::from(b);
    }

    if total_pixels == 0 {
        return generate_palette(
            &[Oklch {
                l: 0.72,
                c: 0.09,
                h: 345.0,
            }],
            false,
            style,
        );
    }

    const HUE_BUCKETS: usize = 36;
    let mut hue_scores = [0.0f32; HUE_BUCKETS];
    let mut hue_best: [Option<(f32, Oklch)>; HUE_BUCKETS] = [None; HUE_BUCKETS];
    let mut max_chroma = 0.0f32;
    let total_f = total_pixels as f32;

    for bin in &bins {
        if bin[0] == 0 {
            continue;
        }
        let cnt = bin[0] as f32;
        let rgb = [
            (bin[1] as f32 / cnt).round().clamp(0.0, 255.0) as u8,
            (bin[2] as f32 / cnt).round().clamp(0.0, 255.0) as u8,
            (bin[3] as f32 / cnt).round().clamp(0.0, 255.0) as u8,
        ];
        let lch = srgb_to_oklch(rgb);
        max_chroma = max_chroma.max(lch.c);
        if lch.l < 0.13 || lch.l > 0.98 || lch.c < 0.015 {
            continue;
        }
        let prop = cnt / total_f;
        let mid_bonus = if (0.24..=0.88).contains(&lch.l) { 1.0 } else { 0.45 };
        let chroma_weight = 0.15 + (lch.c / 0.085).clamp(0.0, 2.4) * 1.75;
        let score = prop * chroma_weight * mid_bonus;
        let bucket = ((lch.h / 10.0).floor() as usize).min(HUE_BUCKETS - 1);
        hue_scores[bucket] += score;
        if hue_best[bucket].is_none_or(|(best_s, _)| score > best_s) {
            hue_best[bucket] = Some((score, lch));
        }
    }

    // Material circular hue smoothing across adjacent 10-degree sectors.
    let mut smoothed: Vec<(f32, usize, Oklch)> = Vec::new();
    for b in 0..HUE_BUCKETS {
        let Some((_, rep)) = hue_best[b] else {
            continue;
        };
        let prev = (b + HUE_BUCKETS - 1) % HUE_BUCKETS;
        let next = (b + 1) % HUE_BUCKETS;
        let agg = hue_scores[prev] * 0.5 + hue_scores[b] + hue_scores[next] * 0.5;
        smoothed.push((agg, b, rep));
    }
    smoothed.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut chosen: Vec<Oklch> = Vec::with_capacity(3);
    for (_, _, lch) in smoothed {
        if chosen
            .iter()
            .all(|&prev| hue_distance_deg(prev.h, lch.h) >= 34.0)
        {
            chosen.push(lch);
        }
        if chosen.len() == 3 {
            break;
        }
    }

    let is_grayscale = chosen.is_empty() || max_chroma < 0.028;
    if chosen.is_empty() {
        let l = (lum_sum / total_pixels as f64) as f32;
        chosen.push(Oklch {
            l: l.clamp(0.4, 0.8),
            c: 0.015,
            h: 220.0,
        });
    }
    generate_palette(&chosen, is_grayscale, style)
}

/// Generates a 6-color Material palette from config hex colors (e.g. Gradient top/bottom or Solid).
pub fn extract_material_from_hex_seeds(hexes: &[&str], style: MaterialStyle) -> [String; 6] {
    let mut seeds: Vec<Oklch> = hexes
        .iter()
        .filter_map(|s| parse_hex_rgb(s).map(srgb_to_oklch))
        .collect();
    seeds.sort_by(|a, b| b.c.total_cmp(&a.c));
    let is_grayscale = seeds.is_empty() || seeds.iter().all(|s| s.c < 0.025);
    generate_palette(&seeds, is_grayscale, style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_and_oklch_gamut_mapping_preserve_readability() {
        assert_eq!(parse_hex_rgb("a8d8ff"), Some([0xA8, 0xD8, 0xFF]));
        assert_eq!(normalize_hex_rgb(" #38bdf8 "), Some("#38BDF8".into()));
        assert_eq!(parse_hex_rgb("#12345x"), None);

        for hex in ["#38BDF8", "#F4A6B8", "#FFD07B", "#FFFFFF", "#808080"] {
            let rgb = parse_hex_rgb(hex).unwrap();
            let back = oklch_to_srgb(srgb_to_oklch(rgb));
            for i in 0..3 {
                assert!(
                    rgb[i].abs_diff(back[i]) <= 2,
                    "{hex}: {rgb:?} -> {back:?}"
                );
            }
        }

        let brighter = nudge_hex_lightness("#D97757", 0.08).unwrap();
        let l_before = srgb_to_oklch(parse_hex_rgb("#D97757").unwrap()).l;
        let l_after = srgb_to_oklch(parse_hex_rgb(&brighter).unwrap()).l;
        assert!(l_after > l_before);
    }

    #[test]
    fn material_rgba_extraction_favors_vivid_seed_over_dark_background() {
        // 85% near-black background + 15% warm amber-gold highlights (like dark album artwork).
        let mut rgba = Vec::with_capacity(1000 * 4);
        for i in 0..1000 {
            if i < 850 {
                rgba.extend_from_slice(&[8, 6, 10, 255]);
            } else {
                rgba.extend_from_slice(&[240, 185, 65, 255]);
            }
        }

        for style in MaterialStyle::ALL {
            let pal = extract_material_from_rgba(&rgba, *style);
            assert_eq!(pal.len(), 6);
            for c in &pal {
                let rgb = parse_hex_rgb(c).expect("valid #RRGGBB");
                let lch = srgb_to_oklch(rgb);
                assert!(lch.l >= 0.65, "tone too dark in {style:?}: {c} ({})", lch.l);
            }
        }

        let tonal = extract_material_from_rgba(&rgba, MaterialStyle::TonalSpot);
        let hero = srgb_to_oklch(parse_hex_rgb(&tonal[1]).unwrap());
        assert!(
            hue_distance_deg(hero.h, 80.0) < 35.0,
            "expected warm gold hue near 80 deg, got {} ({})",
            hero.h,
            tonal[1]
        );

        let mono = extract_material_from_rgba(&rgba, MaterialStyle::Monochrome);
        let vib = extract_material_from_rgba(&rgba, MaterialStyle::Vibrant);
        let c_mono = srgb_to_oklch(parse_hex_rgb(&mono[1]).unwrap()).c;
        let c_vib = srgb_to_oklch(parse_hex_rgb(&vib[1]).unwrap()).c;
        assert!(c_mono < 0.03 && c_vib > 0.08, "c_mono={c_mono}, c_vib={c_vib}");
    }

    #[test]
    fn gradient_seeds_produce_six_valid_material_colors() {
        let pal = extract_material_from_hex_seeds(&["#1A0B12", "#2A1238"], MaterialStyle::Content);
        assert_eq!(pal.len(), 6);
        for c in &pal {
            assert!(parse_hex_rgb(c).is_some());
        }
    }
}
