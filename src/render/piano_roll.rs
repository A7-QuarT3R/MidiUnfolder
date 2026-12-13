use super::{Canvas, Playhead, Scene};
use crate::core::midi::{MidiSong, NoteEvent};
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::{
        mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
        view::NoFrustumCulling,
    },
    sprite::AlphaMode2d,
};

// Leaves cover 64 sorted onsets. Internal maxima allow a sustained key from far before the
// page to be found without scanning every intervening note.
const BLOCK: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PitchFraming {
    pub low: u8,
    pub high: u8,
    /// Duration-weighted pitch center (blended mean + median inside `[low, high]`).
    pub centroid: f32,
}

fn weighted_quantile(weights: &[f64; 128], total_w: f64, lo: u8, hi: u8, q: f64) -> u8 {
    let target = (total_w * q.clamp(0.0, 1.0)).max(0.0);
    let mut acc = 0.0;
    for p in lo..=hi {
        let w = weights[usize::from(p)];
        if w > 0.0 {
            acc += w;
            if acc >= target {
                return p;
            }
        }
    }
    hi
}

impl PitchFraming {
    pub fn compute(notes: &[NoteEvent], cfg: &crate::config::Config) -> Option<Self> {
        let mut weights = [0.0f64; 128];
        let mut raw_low = u8::MAX;
        let mut raw_high = u8::MIN;
        let mut visible_count = 0usize;
        let mut total_w = 0.0f64;

        for n in notes {
            if cfg.is_note_hidden_from_roll(n.track, n.channel) {
                continue;
            }
            let w = (n.end_beat - n.start_beat).clamp(0.25, 4.0);
            weights[usize::from(n.pitch)] += w;
            total_w += w;
            visible_count += 1;
            raw_low = raw_low.min(n.pitch);
            raw_high = raw_high.max(n.pitch);
        }

        if visible_count == 0 || total_w <= 0.0 {
            return None;
        }

        let distinct = weights.iter().filter(|&&w| w > 0.0).count();
        // Trim rare extreme high/low outlier spikes (1.5% weighted tails with 1-semitone grace)
        // on full pieces, while keeping every note on short or narrow fixtures.
        let (low, high) = if visible_count >= 24 && distinct > 6 {
            let q_lo = weighted_quantile(&weights, total_w, raw_low, raw_high, 0.015);
            let q_hi = weighted_quantile(&weights, total_w, raw_low, raw_high, 0.985);
            let eff_lo = q_lo.saturating_sub(1).clamp(raw_low, raw_high);
            let eff_hi = q_hi.saturating_add(1).clamp(eff_lo, raw_high);
            (eff_lo, eff_hi)
        } else {
            (raw_low, raw_high)
        };

        let mut kept_w = 0.0f64;
        let mut weighted_sum = 0.0f64;
        for p in low..=high {
            let w = weights[usize::from(p)];
            if w > 0.0 {
                kept_w += w;
                weighted_sum += w * f64::from(p);
            }
        }
        let mean = if kept_w > 0.0 {
            (weighted_sum / kept_w) as f32
        } else {
            (f32::from(low) + f32::from(high)) * 0.5
        };
        let median = f32::from(weighted_quantile(&weights, kept_w, low, high, 0.5));
        let centroid = (mean + median) * 0.5;

        Some(Self {
            low,
            high,
            centroid,
        })
    }
}

#[derive(Resource)]
pub(super) struct RollIndex {
    tree: Vec<f64>,
    leaves: usize,
    pub chord_changes: Vec<f64>,
    pub pitch_framing: Option<PitchFraming>,
}
impl RollIndex {
    pub fn new(song: &MidiSong, cfg: &crate::config::Config) -> Self {
        let leaves = song.notes.len().div_ceil(BLOCK).max(1).next_power_of_two();
        let mut tree = vec![f64::NEG_INFINITY; leaves * 2];
        let mut chord_changes = Vec::new();
        for (i, n) in song.notes.iter().enumerate() {
            if !cfg.is_note_hidden_from_roll(n.track, n.channel) {
                let node = &mut tree[leaves + i / BLOCK];
                *node = node.max(n.end_beat);
            }
            if n.channel != 9 {
                chord_changes.extend([
                    n.start_sec,
                    n.sustained_end_sec,
                    n.sustained_end_sec + f64::from(cfg.general.chord_window_ms) / 1000.,
                ]);
            }
        }
        for i in (1..leaves).rev() {
            tree[i] = tree[2 * i].max(tree[2 * i + 1]);
        }
        chord_changes.sort_by(f64::total_cmp);
        chord_changes.dedup();
        let pitch_framing = PitchFraming::compute(&song.notes, cfg);
        Self {
            tree,
            leaves,
            chord_changes,
            pitch_framing,
        }
    }

    fn visit(
        &self,
        notes: &[NoteEvent],
        left: f64,
        through: f64,
        mut draw: impl FnMut(&NoteEvent),
    ) {
        let end = notes.partition_point(|n| n.start_beat <= through);
        if end == 0 {
            return;
        }
        // Stack depth for a power-of-two segment tree (`leaves <= 2^24`) never exceeds ~26.
        let mut stack = [(0usize, 0usize, 0usize); 48];
        stack[0] = (1, 0, self.leaves);
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let (node, lo, hi) = stack[sp];
            if lo * BLOCK >= end || self.tree[node] < left {
                continue;
            }
            if hi - lo == 1 {
                for n in &notes[lo * BLOCK..(hi * BLOCK).min(end)] {
                    if n.end_beat >= left {
                        draw(n);
                    }
                }
            } else {
                let mid = (lo + hi) / 2;
                stack[sp] = (node * 2 + 1, mid, hi);
                stack[sp + 1] = (node * 2, lo, mid);
                sp += 2;
            }
        }
    }
}

#[derive(Resource)]
pub(crate) struct BatchMesh(pub Handle<Mesh>);
#[derive(Resource)]
pub(crate) struct HudBatchMesh(pub Handle<Mesh>);

pub(super) fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    let mat = materials.add(ColorMaterial {
        alpha_mode: AlphaMode2d::Blend,
        ..default()
    });
    let roll_mesh = meshes.add(Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    ));
    commands.spawn((
        Mesh2d(roll_mesh.clone()),
        MeshMaterial2d(mat.clone()),
        NoFrustumCulling,
        Transform::default(),
    ));
    commands.insert_resource(BatchMesh(roll_mesh));

    let hud_mesh = meshes.add(Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    ));
    commands.spawn((
        Mesh2d(hud_mesh.clone()),
        MeshMaterial2d(mat),
        NoFrustumCulling,
        Transform::from_xyz(0., 0., 2.),
    ));
    commands.insert_resource(HudBatchMesh(hud_mesh));
}

pub(super) struct Batch<'a> {
    canvas: &'a Canvas,
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}
impl<'a> Batch<'a> {
    pub fn take(mesh: &mut Mesh, canvas: &'a Canvas) -> Self {
        let mut positions = match mesh.remove_attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(VertexAttributeValues::Float32x3(v)) => v,
            _ => vec![],
        };
        let mut colors = match mesh.remove_attribute(Mesh::ATTRIBUTE_COLOR) {
            Some(VertexAttributeValues::Float32x4(v)) => v,
            _ => vec![],
        };
        let mut indices = match mesh.remove_indices() {
            Some(Indices::U32(v)) => v,
            _ => vec![],
        };
        positions.clear();
        colors.clear();
        indices.clear();
        Self {
            canvas,
            positions,
            colors,
            indices,
        }
    }
    fn point(&mut self, x: f32, y: f32, color: LinearRgba) {
        self.positions
            .push([x - self.canvas.w * 0.5, self.canvas.h * 0.5 - y, 0.]);
        self.colors.push(color.to_f32_array());
    }
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: LinearRgba) {
        if w <= 0. || h <= 0. || color.alpha <= 0. {
            return;
        }
        let i = self.positions.len() as u32;
        self.point(x, y, color);
        self.point(x + w, y, color);
        self.point(x + w, y + h, color);
        self.point(x, y + h, color);
        self.indices.extend([i, i + 2, i + 1, i, i + 3, i + 2]);
    }
    pub fn circle(&mut self, x: f32, y: f32, r: f32, color: LinearRgba) {
        const UNIT_CIRCLE_12: [(f32, f32); 12] = [
            (1.0, 0.0),
            (0.866_025_4, 0.5),
            (0.5, 0.866_025_4),
            (0.0, 1.0),
            (-0.5, 0.866_025_4),
            (-0.866_025_4, 0.5),
            (-1.0, 0.0),
            (-0.866_025_4, -0.5),
            (-0.5, -0.866_025_4),
            (0.0, -1.0),
            (0.5, -0.866_025_4),
            (0.866_025_4, -0.5),
        ];
        let start = self.positions.len() as u32;
        self.point(x, y, color);
        for (i, &(c, s)) in UNIT_CIRCLE_12.iter().enumerate() {
            let idx = i as u32;
            self.point(x + c * r, y + s * r, color);
            self.indices
                .extend([start, start + 1 + (idx + 1) % 12, start + idx + 1]);
        }
    }
    pub fn outline(&mut self, x: f32, y: f32, w: f32, h: f32, stroke: f32, color: LinearRgba) {
        if w <= 0.05 || h <= 0.05 || color.alpha <= 0. {
            return;
        }
        let sx = stroke.min(w * 0.5);
        let sy = stroke.min(h * 0.5);
        self.rect(x, y, w, sy, color);
        if h > sy {
            self.rect(x, y + h - sy, w, sy, color);
        }
        let inner_h = h - 2.0 * sy;
        if inner_h > 0.01 {
            self.rect(x, y + sy, sx, inner_h, color);
            if w > sx {
                self.rect(x + w - sx, y + sy, sx, inner_h, color);
            }
        }
    }
    pub fn finish(self, mesh: &mut Mesh) {
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_indices(Indices::U32(self.indices));
    }
}

/// Vertical pitch-to-Y mapping anchored to the piece's density centroid with unrestricted linear spacing.
#[derive(Clone, Copy, Debug)]
pub(super) struct VerticalLayout {
    pitch_mid: f32,
    center_y: f32,
    step: f32,
    canvas_h: f32,
}

impl VerticalLayout {
    pub fn new(canvas: &Canvas, framing: &PitchFraming, spacing: f32) -> Self {
        let y_top = canvas.roll_top();
        let y_bottom = canvas.h * 0.785;
        let safe_height = (y_bottom - y_top).max(1.0);
        let center_y = (y_top + y_bottom) * 0.5;
        let pitch_span = f32::from(framing.high - framing.low) + 4.;
        let max_base_step = 15.0 * canvas.unit();
        let base_step = ((safe_height * 0.90) / pitch_span).min(max_base_step);

        let box_mid = (f32::from(framing.low) + f32::from(framing.high)) * 0.5;
        let desired_anchor = box_mid + (framing.centroid - box_mid) * 0.75;
        let half_fit = (safe_height * 0.5) / base_step.max(1e-4);
        let bound_lo = f32::from(framing.high) + 2.0 - half_fit;
        let bound_hi = f32::from(framing.low) - 2.0 + half_fit;
        let pitch_mid = desired_anchor.clamp(bound_lo.min(bound_hi), bound_lo.max(bound_hi));

        Self {
            pitch_mid,
            center_y,
            step: base_step * spacing,
            canvas_h: canvas.h,
        }
    }

    pub fn calc_y(&self, pitch: u8) -> f32 {
        self.center_y - (f32::from(pitch) - self.pitch_mid) * self.step
    }

    pub fn is_visible(&self, y: f32, height: f32) -> bool {
        let half = height * 0.5;
        y + half >= 0.0 && y - half <= self.canvas_h
    }
}

pub(super) fn draw(
    batch: &mut Batch,
    canvas: &Canvas,
    song: &MidiSong,
    scene: &Scene,
    index: &RollIndex,
    head: &Playhead,
) {
    let Some(framing) = index.pitch_framing else {
        return;
    };
    let cfg = &scene.cfg;
    let bars = u64::from(cfg.general.bars_per_page).max(1);
    let bar_idx = head.bar.saturating_sub(1);
    let first = 1 + bar_idx / bars * bars;
    let page_start_q = song.timing.bar_start_quarter(first);
    let page_end_q = song.timing.bar_start_quarter(first.saturating_add(bars));
    let page_dur_q = (page_end_q - page_start_q).max(1e-4);

    let u = canvas.unit();
    let x0 = canvas.w * 0.028;
    let width = canvas.w - 2. * x0;
    let layout = VerticalLayout::new(canvas, &framing, cfg.visual.note_vertical_spacing);
    let calc_y = |pitch: u8| -> f32 { layout.calc_y(pitch) };
    let calc_x = |q: f64, start_q: f64, dur_q: f64| -> f32 {
        x0 + ((q - start_q) / dur_q) as f32 * width
    };

    // 1. Previous page disappearance animation (vertical thinning + left-to-right contraction, crisp solid opacity)
    let exit_dur_q = f64::from(cfg.visual.note_fade_beats);
    if first > bars && exit_dur_q > 1e-4 && head.quarter < page_start_q + exit_dur_q {
        let prev_first = first - bars;
        let prev_start_q = song.timing.bar_start_quarter(prev_first);
        let prev_end_q = page_start_q;
        let prev_dur_q = (prev_end_q - prev_start_q).max(1e-4);

        let exit_elapsed = (head.quarter - page_start_q).max(0.0);
        let exit_t = (exit_elapsed / exit_dur_q).clamp(0.0, 1.0) as f32;

        let (height_factor, shrink_x) = cfg.visual.exit_factors(exit_t);
        let prev_end_factor = cfg.visual.emerge_factor(1.0);

        if height_factor > 0.001 && prev_end_factor > 0.001 {
            index.visit(&song.notes, prev_start_q, prev_end_q, |n| {
                if cfg.is_note_hidden_from_roll(n.track, n.channel)
                    || n.pitch < framing.low
                    || n.pitch > framing.high
                    || n.start_beat >= prev_end_q - 1e-5
                    || n.end_beat <= prev_start_q + 1e-5
                {
                    return;
                }
                let note_start = n.start_beat.max(prev_start_q);
                let note_end = n.end_beat.min(prev_end_q);
                if note_end <= note_start + 1e-4 {
                    return;
                }
                let full_left = calc_x(note_start, prev_start_q, prev_dur_q);
                let full_right = calc_x(note_end, prev_start_q, prev_dur_q);
                let full_w = (full_right - full_left).max(0.0);
                let reached_w = full_w * prev_end_factor;
                let reached_right = full_left + reached_w;

                let cur_left = full_left + reached_w * shrink_x;
                let cur_w = (reached_right - cur_left).max(0.0);
                if cur_w <= 0.01 {
                    return;
                }

                let y = calc_y(n.pitch);
                let target_h = cfg.visual.note_active_height * u * height_factor;
                // Keep 0.95 solid opacity through visible thinning; once narrower than 1 physical pixel,
                // preserve smooth sub-pixel coverage so Msaa::Off never drops lines unevenly by pitch.
                const MIN_SUBPIXEL_PX: f32 = 1.05;
                let (height, alpha) = if target_h >= MIN_SUBPIXEL_PX {
                    (target_h, 0.95)
                } else {
                    (MIN_SUBPIXEL_PX, 0.95 * (target_h / MIN_SUBPIXEL_PX))
                };
                let color = scene.track_color(n.track);
                let col = LinearRgba::new(color.red, color.green, color.blue, alpha);

                if layout.is_visible(y, height) {
                    batch.rect(cur_left, y - height * 0.5, cur_w, height, col);
                }
            });
        }
    }

    // 2. Current page notes:
    // Notes grow directly as uniform-height bars from left to right starting strictly at note onset.
    // Remaining duration up to page_end_q is scaled by note_emerge_speed (1.0 completes right
    // at page_end_q; >1.0 completes earlier) and shaped by (note_emerge_ease, note_emerge_snap).
    let emerge_finish_q = page_end_q;

    index.visit(&song.notes, page_start_q, page_end_q, |n| {
        if cfg.is_note_hidden_from_roll(n.track, n.channel)
            || n.pitch < framing.low
            || n.pitch > framing.high
            || n.start_beat >= page_end_q - 1e-5
            || n.end_beat <= page_start_q + 1e-5
        {
            return;
        }

        let note_start = n.start_beat.max(page_start_q);
        let note_end = n.end_beat.min(page_end_q);
        if note_end <= note_start + 1e-4 {
            return;
        }

        let full_left = calc_x(note_start, page_start_q, page_dur_q);
        let full_right = calc_x(note_end, page_start_q, page_dur_q);
        let full_w = (full_right - full_left).max(0.0);
        if full_w <= 0.01 {
            return;
        }

        // Each note begins emerging exactly when it is played (onset reached)
        let emerge_start_q = note_start;

        // If current time hasn't reached the note's emergence start, do not render it.
        // Absolutely no line appears prematurely on the screen.
        if head.quarter < emerge_start_q {
            return;
        }

        // Calculate growth factor using configured emergence speed and easing aggressiveness:
        let factor = if head.quarter >= emerge_finish_q {
            cfg.visual.emerge_factor(1.0)
        } else {
            let dur = (emerge_finish_q - emerge_start_q).max(1e-4);
            let prog = ((head.quarter - emerge_start_q) / dur).clamp(0.0, 1.0) as f32;
            cfg.visual.emerge_factor(prog)
        };

        let cur_right = full_left + full_w * factor;

        let w = (cur_right - full_left).max(0.0);
        if w <= 0.01 {
            return;
        }

        let y = calc_y(n.pitch);
        let base_color = scene.track_color(n.track);

        // Always full active height (粗线条) on the current page!
        let height = cfg.visual.note_active_height * u;

        // No sounding glow/highlight: pure track color with clean alpha
        let col = LinearRgba::new(base_color.red, base_color.green, base_color.blue, 0.95);

        if layout.is_visible(y, height) {
            batch.rect(full_left, y - height * 0.5, w, height, col);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interval_query_finds_long_notes_before_the_page_and_bounded_onsets() {
        let mut notes = Vec::new();
        for i in 0..15_001 {
            let beat = i as f64;
            let end = if i == 0 { 15_000. } else { beat + 0.5 };
            notes.push(NoteEvent {
                id: i,
                track: 0,
                channel: 0,
                pitch: 60,
                velocity: 90,
                start_sec: beat,
                end_sec: end,
                sustained_end_sec: end,
                start_beat: beat,
                end_beat: end,
            });
        }
        let mut song =
            MidiSong::parse(include_bytes!("../../tests/fixtures/meter-pedal.mid"), true).unwrap();
        song.notes = notes;
        let cfg = crate::config::Config::from_toml(
            crate::config::DEFAULT_TOML,
            std::path::Path::new(""),
            Default::default(),
        )
        .unwrap();
        let index = RollIndex::new(&song, &cfg);
        let mut ids = vec![];
        index.visit(&song.notes, 14_990., 14_992., |n| ids.push(n.id));
        assert_eq!(ids, [0, 14_990, 14_991, 14_992]);
    }

    #[test]
    fn vertical_layout_is_linear_and_independent_of_track_count() {
        let canvas = Canvas { w: 1920., h: 1080. };
        let framing = PitchFraming {
            low: 24,
            high: 104,
            centroid: 64.0,
        };
        let y_top = canvas.roll_top();
        let y_bottom = canvas.h * 0.785;
        let pitch_span = f32::from(framing.high - framing.low) + 4.;
        let base_step = ((y_bottom - y_top) * 0.90) / pitch_span;

        let airy = VerticalLayout::new(&canvas, &framing, 1.6);
        for p in framing.low..framing.high {
            let step_p = airy.calc_y(p) - airy.calc_y(p + 1);
            assert!(
                (step_p - base_step * 1.6).abs() < 1e-3,
                "non-uniform spacing at {p}: {step_p} vs {}",
                base_step * 1.6
            );
        }
        // Symmetric recentering around centroid on neutral framing keeps both extremes in stage bounds.
        let base = VerticalLayout::new(&canvas, &framing, 1.0);
        assert!(base.calc_y(framing.high) >= y_top - 1e-3);
        assert!(base.calc_y(framing.low) <= y_bottom + 1e-3);
    }

    #[test]
    fn pitch_framing_trims_sparse_outliers_and_recenters_weighted_centroid() {
        let cfg = crate::config::Config::from_toml(
            crate::config::DEFAULT_TOML,
            std::path::Path::new(""),
            Default::default(),
        )
        .unwrap();
        let mut notes = Vec::new();
        let mut push_note = |pitch: u8, dur_beat: f64| {
            let id = notes.len();
            notes.push(NoteEvent {
                id,
                track: 0,
                channel: 0,
                pitch,
                velocity: 90,
                start_sec: id as f64 * 0.25,
                end_sec: id as f64 * 0.25 + dur_beat,
                sustained_end_sec: id as f64 * 0.25 + dur_beat,
                start_beat: id as f64,
                end_beat: id as f64 + dur_beat,
            });
        };
        // Sparse isolated outliers far below/above core body (48..76, weighted toward upper register 68..74).
        push_note(20, 0.25);
        push_note(108, 0.25);
        for i in 0..80 {
            let p = if i % 4 == 0 { 52 + (i % 6) as u8 } else { 68 + (i % 7) as u8 };
            push_note(p, 1.0);
        }

        let framing = PitchFraming::compute(&notes, &cfg).unwrap();
        assert!(framing.low >= 51 && framing.low <= 53, "low={}", framing.low);
        assert!(framing.high >= 74 && framing.high <= 76, "high={}", framing.high);
        assert!(framing.centroid > 66.0);

        // Density-weighted framing centers the dense core near stage_mid instead of sagging low/high.
        let canvas = Canvas { w: 1920., h: 1080. };
        let layout = VerticalLayout::new(&canvas, &framing, 1.0);
        let stage_mid = (canvas.roll_top() + canvas.h * 0.785) * 0.5;
        let centroid_y = layout.calc_y(framing.centroid.round() as u8);
        assert!((centroid_y - stage_mid).abs() < 25.0, "centroid_y={centroid_y}, stage_mid={stage_mid}");

        // Narrow range keeps compact proportions via max_base_step rather than stretching edge-to-edge.
        let narrow = PitchFraming {
            low: 60,
            high: 67,
            centroid: 63.5,
        };
        let narrow_layout = VerticalLayout::new(&canvas, &narrow, 1.0);
        assert!((narrow_layout.calc_y(60) - narrow_layout.calc_y(67)) < 120.0);
    }
}
