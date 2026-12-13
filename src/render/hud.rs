use super::{
    Canvas, Playhead, Scene,
    piano_roll::{Batch, RollIndex},
};
use crate::core::{chord::ChordEstimate, midi::MidiSong};
use bevy::{prelude::*, sprite::Anchor, text::LineBreak};

#[derive(Clone, Copy)]
enum Corner {
    TL,
    TR,
    BL,
    BR,
}
#[derive(Component, Clone, Copy)]
pub(super) struct Placement {
    corner: Corner,
    x: f32,
    y: f32,
    size: f32,
    offset_x: f32,
    offset_y: f32,
    z: f32,
}
impl Placement {
    fn transform(self, c: &Canvas) -> Transform {
        let u = c.unit();
        let x = match self.corner {
            Corner::TL | Corner::BL => self.x * u,
            _ => c.w - self.x * u,
        };
        let y = match self.corner {
            Corner::TL | Corner::TR => self.y * u,
            _ => c.h - self.y * u,
        };
        Transform::from_xyz(
            x + self.offset_x * u - c.w / 2.,
            c.h / 2. - (y + self.offset_y * u),
            self.z,
        )
    }
}

const EDGE_SHADOW_DIRS: [(f32, f32); 8] = [
    (-1.0, 0.0),
    (1.0, 0.0),
    (0.0, -1.0),
    (0.0, 1.0),
    (-0.707, -0.707),
    (0.707, -0.707),
    (-0.707, 0.707),
    (0.707, 0.707),
];
#[derive(Component, Clone, Copy)]
pub(super) enum Field {
    Static,
    Clock {
        row: usize,
        group: usize,
        column: usize,
    },
    Stat(usize),
    Primary,
    Classes,
    Alternatives(usize),
}
#[derive(Component)]
pub(super) struct LogPart {
    track: usize,
    back: usize,
    font_size: f32,
}
#[derive(Component)]
pub(super) struct ScriptSpan {
    font_size: f32,
}
#[derive(Resource)]
pub(super) struct HudFont(pub Handle<Font>);

pub(super) fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x2FFF
            | 0x3000..=0x30FF
            | 0x3100..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF01..=0xFFEF
            | 0x20000..=0x323AF
    )
}

pub(super) fn split_script_runs(text: &str) -> Vec<(bool, &str)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut runs = Vec::new();
    let mut run_start = 0usize;
    let mut current_cjk: Option<bool> = None;
    for (idx, ch) in text.char_indices() {
        let ch_cjk = if ch == ' ' {
            current_cjk.unwrap_or(false)
        } else {
            is_cjk_char(ch)
        };
        match current_cjk {
            None => {
                current_cjk = Some(ch_cjk);
                run_start = idx;
            }
            Some(prev) if prev != ch_cjk => {
                runs.push((prev, &text[run_start..idx]));
                current_cjk = Some(ch_cjk);
                run_start = idx;
            }
            Some(_) => {}
        }
    }
    if let Some(last_cjk) = current_cjk {
        runs.push((last_cjk, &text[run_start..]));
    }
    runs
}
#[derive(Resource)]
pub(super) struct NunitoFont(pub Handle<Font>);
#[derive(Resource)]
pub(super) struct NunitoExtraLightFont(pub Handle<Font>);
#[derive(Default)]
pub(super) struct Cache {
    harmony_key: Option<usize>,
    harmony: ChordEstimate,
    logs: Vec<(usize, Vec<String>)>,
}

fn white(alpha: f32) -> LinearRgba {
    LinearRgba::new(1., 1., 1., alpha)
}
fn black(alpha: f32) -> LinearRgba {
    LinearRgba::new(0., 0., 0., alpha)
}
fn track_layout(canvas: &Canvas, track_count: usize) -> (f32, f32, f32, f32, f32) {
    let (step, track_size) = canvas.track_metrics(track_count);
    let track_left = 54. + track_size * 4.6;
    let log_dist = track_left + 54.;
    // Center the status dot horizontally between the event log's right edge and "Track XX".
    let dot_dist = (track_left + log_dist) * 0.5 + 0.5;
    (step, track_size, track_left, dot_dist, log_dist)
}
fn stat_line(label: &str, played: usize, total: usize) -> String {
    let width = total.to_string().len();
    let pct = if total == 0 {
        0.
    } else {
        100. * played as f64 / total as f64
    };
    format!("{label}  {played:>width$} / {total} ({pct:>6.2}%)")
}

pub(super) fn perc_panel_left_norm(song: &MidiSong) -> f32 {
    let max_beats = song
        .timing
        .meters
        .iter()
        .map(|m| usize::from(m.meter.numerator.max(1)))
        .max()
        .unwrap_or(4);
    let canonical = Canvas { w: 1920., h: 1080. };
    let dash = beat_dash_layout(&canonical, max_beats);
    let right = dash.dash_start_x
        + dash.beat_count as f32 * dash.dash_w
        + dash.beat_count.saturating_sub(1) as f32 * dash.dash_gap;
    right + 18.0
}

fn perc_track_metrics(count: usize) -> (f32, f32, f32) {
    let count = count.max(1);
    // Align the lowest track text baseline flush with the beat-dash horizontal line (y=50),
    // and cap the topmost track label's upper edge flush with "Time"'s upper edge (~205.5).
    let dash_bottom_from_bottom = 49.4_f32;
    let time_top_from_bottom = 205.5_f32;
    let baseline_off = 0.28_f32;
    let cap_off = 0.45_f32;

    if count == 1 {
        let size = 16.0_f32;
        return (dash_bottom_from_bottom + baseline_off * size, 19.5, size);
    }

    let gaps = (count - 1) as f32;
    let span = time_top_from_bottom - dash_bottom_from_bottom;
    let total_glyph = baseline_off + cap_off;
    let fixed_size_step = (span - total_glyph * 16.0) / gaps;
    let step = if fixed_size_step >= 16.0 / 0.88 {
        19.5_f32.min(fixed_size_step)
    } else {
        (span / (gaps + total_glyph * 0.88)).min(19.5)
    };
    let size = 16.0_f32.min(step * 0.88);
    let bottom_from_bottom = dash_bottom_from_bottom + baseline_off * size;
    let top_from_bottom = bottom_from_bottom + gaps * step;
    (top_from_bottom, step, size)
}

fn draw_track_dot(
    batch: &mut Batch,
    dot_x: f32,
    dot_y: f32,
    u: f32,
    pulse: f32,
    c: LinearRgba,
) {
    let gain = 0.55 + 0.9 * pulse;
    let dot_r = (2.3 + 1.2 * pulse) * u;
    batch.circle(dot_x, dot_y, dot_r + 1.4 * u, black(0.75));
    batch.circle(
        dot_x,
        dot_y,
        dot_r,
        LinearRgba::new(
            c.red * gain,
            c.green * gain,
            c.blue * gain,
            0.42 + 0.55 * pulse,
        ),
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "Helper spawns foreground and outline copies of a single HUD label or mixed-script label"
)]
fn spawn_hud_copies(
    commands: &mut Commands,
    canvas: &Canvas,
    p: Placement,
    alpha: f32,
    anchor: Anchor,
    field: Field,
    base_font: &Handle<Font>,
    cjk_font: &Handle<Font>,
    value: &str,
    runs: Option<&[(bool, &str)]>,
) -> (Entity, Vec<Entity>) {
    let justify = match anchor {
        Anchor::CenterRight => JustifyText::Right,
        Anchor::Center => JustifyText::Center,
        _ => JustifyText::Left,
    };
    let edge_r = (p.size * 0.055).clamp(1.15, 2.5);
    let edge_alpha = (alpha * 0.92).clamp(0.55, 0.92);
    let drop_alpha = (alpha * 0.55).clamp(0.30, 0.58);

    let mut spawn_one = |placement: Placement, col: LinearRgba| {
        let root_text = if runs.is_some() { "" } else { value };
        let mut ec = commands.spawn((
            Text2d::new(root_text),
            TextFont {
                font: base_font.clone(),
                font_size: placement.size * canvas.unit(),
                ..default()
            },
            TextLayout::new(justify, LineBreak::NoWrap),
            TextColor(Color::LinearRgba(col)),
            anchor,
            placement.transform(canvas),
            placement,
            field,
        ));
        if let Some(segs) = runs {
            ec.with_children(|parent| {
                for &(is_cjk, seg) in segs {
                    parent.spawn((
                        TextSpan::new(seg),
                        TextFont {
                            font: if is_cjk { cjk_font.clone() } else { base_font.clone() },
                            font_size: placement.size * canvas.unit(),
                            ..default()
                        },
                        TextColor(Color::LinearRgba(col)),
                        ScriptSpan {
                            font_size: placement.size,
                        },
                    ));
                }
            });
        }
        ec.id()
    };

    let mut bgs = Vec::with_capacity(EDGE_SHADOW_DIRS.len() + 1);
    for &(dx, dy) in &EDGE_SHADOW_DIRS {
        bgs.push(spawn_one(
            Placement {
                offset_x: dx * edge_r,
                offset_y: dy * edge_r,
                z: 2.75,
                ..p
            },
            black(edge_alpha),
        ));
    }
    bgs.push(spawn_one(
        Placement {
            offset_x: edge_r * 1.4,
            offset_y: edge_r * 1.4,
            z: 2.65,
            ..p
        },
        black(drop_alpha),
    ));
    let fg = spawn_one(p, white(alpha));
    (fg, bgs)
}

pub(super) fn setup(
    mut commands: Commands,
    font: Res<HudFont>,
    nunito_font: Res<NunitoFont>,
    nunito_extralight: Res<NunitoExtraLightFont>,
    scene: Res<Scene>,
    percussion: Res<super::percussion::PercussionIndex>,
    canvas: Res<Canvas>,
) {
    let pos = |corner, x, y, size| Placement {
        corner,
        x,
        y,
        size,
        offset_x: 0.0,
        offset_y: 0.0,
        z: 3.0,
    };
    for (text, x, y, size, alpha) in [
        (scene.cfg.general.display_title(), 44.0_f32, 66.0_f32, 61.0_f32, 0.95_f32),
        (scene.cfg.general.artist.as_str(), 47.0_f32, 126.0_f32, 29.0_f32, 0.65_f32),
    ] {
        let p = pos(Corner::TL, x, y, size);
        let runs = split_script_runs(text);
        if runs.len() <= 1 {
            let f_handle = if runs.first().is_some_and(|&(cjk, _)| cjk) {
                &font.0
            } else {
                &nunito_font.0
            };
            spawn_hud_copies(
                &mut commands,
                &canvas,
                p,
                alpha,
                Anchor::CenterLeft,
                Field::Static,
                f_handle,
                &font.0,
                text,
                None,
            );
        } else {
            spawn_hud_copies(
                &mut commands,
                &canvas,
                p,
                alpha,
                Anchor::CenterLeft,
                Field::Static,
                &nunito_font.0,
                &font.0,
                text,
                Some(&runs),
            );
        }
    }
    let mut spawn_label = |value: String,
                           p: Placement,
                           alpha: f32,
                           anchor: Anchor,
                           field: Field,
                           f_handle: &Handle<Font>| {
        spawn_hud_copies(
            &mut commands,
            &canvas,
            p,
            alpha,
            anchor,
            field,
            f_handle,
            &font.0,
            &value,
            None,
        )
    };
    for row in 0..2 {
        let size = 19.;
        let y = 54. + row as f32 * 23.;
        spawn_label(
            String::new(),
            pos(Corner::TR, 54., y, size),
            0.85,
            Anchor::CenterRight,
            Field::Stat(row),
            &nunito_font.0,
        );
    }
    let (step, track_size, track_left, _dot_dist, log_dist) =
        track_layout(&canvas, scene.melodic_tracks.len());
    let mut log_roots = Vec::with_capacity(scene.melodic_tracks.len());
    for (row, &(orig_idx, track)) in scene.melodic_tracks.iter().enumerate() {
        let y = 105. + row as f32 * step;
        spawn_label(
            format!("Track {:02}", orig_idx + 1),
            pos(Corner::TR, track_left, y, track_size),
            0.82,
            Anchor::CenterLeft,
            Field::Static,
            &nunito_extralight.0,
        );
        let (fg_root, bg_roots) = spawn_label(
            String::new(),
            pos(Corner::TR, log_dist, y, track_size),
            0.82,
            Anchor::CenterRight,
            Field::Static,
            &nunito_extralight.0,
        );
        log_roots.push((fg_root, bg_roots, track));
    }
    if !percussion.tracks.is_empty() {
        let left_u = scene.perc_panel_left;
        let (top_from_bottom, p_step, p_size) = perc_track_metrics(percussion.tracks.len());
        for (row, ptrk) in percussion.tracks.iter().enumerate() {
            let y = top_from_bottom - row as f32 * p_step;
            spawn_label(
                ptrk.label.clone(),
                pos(Corner::BL, left_u + 15.0, y, p_size),
                0.85,
                Anchor::CenterLeft,
                Field::Static,
                &nunito_extralight.0,
            );
        }
    }
    spawn_label(
        "Time".into(),
        pos(Corner::BL, 272., 197., 19.),
        0.65,
        Anchor::CenterRight,
        Field::Static,
        &nunito_font.0,
    );
    spawn_label(
        "Beat".into(),
        pos(Corner::BL, 272., 115., 19.),
        0.65,
        Anchor::CenterRight,
        Field::Static,
        &nunito_font.0,
    );
    for row in 0..2 {
        let y = if row == 0 { 162. } else { 81. };
        for (group, (right, n)) in [(120., if row == 0 { 2 } else { 3 }), (190., 2), (270., 3)]
            .into_iter()
            .enumerate()
        {
            for column in 0..n {
                spawn_label(
                    String::new(),
                    pos(Corner::BL, right - 22. * (n - 1 - column) as f32, y, 39.),
                    0.91,
                    Anchor::CenterRight,
                    Field::Clock { row, group, column },
                    &nunito_font.0,
                );
            }
        }
        if row == 0 {
            spawn_label(
                ".".into(),
                pos(Corner::BL, 203., y, 34.),
                0.88,
                Anchor::CenterRight,
                Field::Static,
                &nunito_font.0,
            );
        }
    }
    spawn_label(
        "Estimated Chord".into(),
        pos(Corner::BR, 54., 191., 19.),
        0.64,
        Anchor::CenterRight,
        Field::Static,
        &nunito_font.0,
    );
    spawn_label(
        String::new(),
        pos(Corner::BR, 54., 153., 45.),
        0.98,
        Anchor::CenterRight,
        Field::Primary,
        &nunito_font.0,
    );
    spawn_label(
        String::new(),
        pos(Corner::BR, 54., 117., 21.),
        0.72,
        Anchor::CenterRight,
        Field::Classes,
        &nunito_font.0,
    );
    for line in 0..2 {
        spawn_label(
            String::new(),
            pos(Corner::BR, 54., 83. - 22. * line as f32, 17.),
            0.48,
            Anchor::CenterRight,
            Field::Alternatives(line),
            &nunito_font.0,
        );
    }
    for (fg_root, bg_roots, track) in log_roots {
        let mut targets = Vec::with_capacity(bg_roots.len() + 1);
        for (idx, bg) in bg_roots.into_iter().enumerate() {
            let scale = if idx == EDGE_SHADOW_DIRS.len() { 0.55 } else { 0.90 };
            targets.push((bg, Some(scale)));
        }
        targets.push((fg_root, None));
        for (entity, shadow_scale) in targets {
            commands.entity(entity).with_children(|parent| {
                for back in (0..4).rev() {
                    let a = [0.82_f32, 0.58, 0.38, 0.20][back];
                    let col = match shadow_scale {
                        Some(scale) => black((a * scale).clamp(0.24, 0.88)),
                        None => white(a),
                    };
                    parent.spawn((
                        TextSpan::new(""),
                        TextFont {
                            font: nunito_extralight.0.clone(),
                            font_size: track_size * canvas.unit(),
                            ..default()
                        },
                        TextColor(Color::LinearRgba(col)),
                        LogPart {
                            track,
                            back,
                            font_size: track_size,
                        },
                    ));
                }
            });
        }
    }
}

fn clock_cell(s: &str, column: usize, width: usize) -> &str {
    let extra = s.len().saturating_sub(width);
    let start = if column == 0 { 0 } else { extra + column };
    &s[start..extra + column + 1]
}

type ScriptSpanFilter = (Without<Placement>, Without<LogPart>);

pub(super) fn update(
    view: super::FrameView,
    mut cache: Local<Cache>,
    mut labels: Query<(
        &Placement,
        &Field,
        &mut Text2d,
        &mut TextFont,
        &mut Transform,
    )>,
    mut spans: Query<(&LogPart, &mut TextSpan, &mut TextFont), Without<Placement>>,
    mut script_spans: Query<(&ScriptSpan, &mut TextFont), ScriptSpanFilter>,
) {
    let super::FrameView {
        canvas,
        head,
        song,
        scene,
        index,
        ..
    } = view;
    if !canvas.is_changed() && !head.is_changed() {
        return;
    }
    let key = index.chord_changes.partition_point(|&t| t <= head.sec);
    let chord_changed = cache.harmony_key != Some(key);
    if chord_changed {
        cache.harmony = song.chord_at(head.sec, scene.cfg.general.chord_window_ms);
        cache.harmony_key = Some(key);
    }
    let ms = (head.sec * 1000.).floor() as u64;
    let values = [
        [
            format!("{:02}", ms / 60_000),
            format!("{:02}", ms / 1000 % 60),
            format!("{:03}", ms % 1000),
        ],
        [
            format!("{:03}", head.bar),
            format!("{:02}", head.beat),
            format!("{:03}", head.sub),
        ],
    ];
    let progress = song.progress_at(head.sec);
    let stats = [
        stat_line("Num Played Notes:", progress.notes.played, progress.notes.total),
        stat_line("Num Played Events:", progress.events.played, progress.events.total),
    ];
    for (p, field, mut text, mut font, mut transform) in &mut labels {
        if canvas.is_changed() {
            *transform = p.transform(&canvas);
            font.font_size = p.size * canvas.unit();
        }
        let generated;
        let content = match *field {
            Field::Static => continue,
            Field::Clock { row, group, column } => clock_cell(
                &values[row][group],
                column,
                if group == 2 || (group == 0 && row == 1) {
                    3
                } else {
                    2
                },
            ),
            Field::Stat(row) => &stats[row],
            Field::Primary if chord_changed => &cache.harmony.primary,
            Field::Classes if chord_changed => {
                generated = cache.harmony.pitch_classes.join(" ");
                &generated
            }
            Field::Alternatives(line) if chord_changed => {
                let start = (line * 3).min(cache.harmony.candidates.len());
                generated = cache.harmony.candidates
                    [start..(start + 3).min(cache.harmony.candidates.len())]
                    .join("   ");
                &generated
            }
            _ => continue,
        };
        if text.0 != content {
            content.clone_into(&mut text.0);
        }
    }
    cache
        .logs
        .resize_with(song.tracks.len(), || (usize::MAX, Vec::new()));
    for &(_, track) in &scene.melodic_tracks {
        let ids = &song.tracks[track].log_indices;
        let end = ids.partition_point(|&i| song.events[i].sec <= head.sec);
        if cache.logs[track].0 != end {
            let data = ids[end.saturating_sub(4)..end]
                .iter()
                .rev()
                .enumerate()
                .map(|(back, &id)| {
                    let mut label = song.events[id].label();
                    if back != 0 {
                        label.push_str(",  ");
                    }
                    label
                })
                .collect();
            cache.logs[track] = (end, data);
        }
    }
    for (part, mut text, mut font) in &mut spans {
        if canvas.is_changed() {
            font.font_size = part.font_size * canvas.unit();
        }
        let value = cache.logs[part.track]
            .1
            .get(part.back)
            .map_or("", String::as_str);
        if text.0 != value {
            value.clone_into(&mut text.0);
        }
    }
    if canvas.is_changed() {
        let u = canvas.unit();
        for (span, mut font) in &mut script_spans {
            font.font_size = span.font_size * u;
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct BeatDashLayout {
    pub beat_count: usize,
    pub dash_start_x: f32,
    pub dash_w: f32,
    pub dash_gap: f32,
    pub y_line: f32,
}

pub(super) fn beat_dash_layout(canvas: &Canvas, beat_count: usize) -> BeatDashLayout {
    let u = canvas.unit();
    let count = beat_count.max(1);
    let dash_start_x = 295. * u;
    let (dash_w, dash_gap) = if count <= 4 {
        (48. * u, 7. * u)
    } else {
        let total = 260. * u;
        let step = total / count as f32;
        (step * 0.86, step * 0.14)
    };
    BeatDashLayout {
        beat_count: count,
        dash_start_x,
        dash_w,
        dash_gap,
        y_line: canvas.h - 50. * u,
    }
}

pub(super) fn draw(
    batch: &mut Batch,
    canvas: &Canvas,
    song: &MidiSong,
    scene: &Scene,
    _index: &RollIndex,
    percussion: &super::percussion::PercussionIndex,
    head: &Playhead,
) -> BeatDashLayout {
    let u = canvas.unit();
    let h = canvas.h;
    let (step, _track_size, _track_left, dot_dist, _log_dist) =
        track_layout(canvas, scene.melodic_tracks.len());
    for (row, &(_, track)) in scene.melodic_tracks.iter().enumerate() {
        let ids = &song.tracks[track].log_indices;
        let end = ids.partition_point(|&i| song.events[i].sec <= head.sec);
        let pulse = ids[..end].last().map_or(0., |&i| {
            (-8. * (head.sec - song.events[i].sec) as f32).exp()
        });
        draw_track_dot(
            batch,
            canvas.w - dot_dist * u,
            (105. + row as f32 * step) * u,
            u,
            pulse,
            scene.track_color(track),
        );
    }
    if !percussion.tracks.is_empty() {
        let left_u = scene.perc_panel_left;
        let (top_from_bottom, p_step, _) = perc_track_metrics(percussion.tracks.len());
        for (row, ptrk) in percussion.tracks.iter().enumerate() {
            let end = ptrk.hit_secs.partition_point(|&t| t <= head.sec);
            let pulse = ptrk.hit_secs[..end]
                .last()
                .map_or(0., |&t| (-8. * (head.sec - t) as f32).exp());
            draw_track_dot(
                batch,
                (left_u + 4.0) * u,
                h - (top_from_bottom - row as f32 * p_step) * u,
                u,
                pulse,
                scene.perc_track_color(ptrk),
            );
        }
    }
    let accent = scene.accent;

    // Dynamic Beat & Bar rhythm underlines (Issue 4)
    let meter = song.timing.meter_at_sec(head.sec);
    let num = f64::from(meter.numerator.max(1));
    let beat_quarters = meter.beat_quarters();
    let tick_in_beat = f64::from(head.sub);
    let ticks_per_beat = beat_quarters * 480.0;
    let beat_prog = (tick_in_beat / ticks_per_beat).clamp(0.0, 1.0) as f32;
    let bar_prog = (((head.beat as f64 - 1.0).max(0.0) + tick_in_beat / ticks_per_beat) / num).clamp(0.0, 1.0) as f32;

    let y_line = h - 50. * u;

    // Underline for second number (Beat, e.g. 04): represents bar/measure progress
    let beat_num_x = 146. * u;
    let beat_num_w = 44. * u;
    if bar_prog > 0.005 {
        batch.rect(beat_num_x - 1.2 * u, y_line - 1.2 * u, beat_num_w * bar_prog + 2.4 * u, 4.0 * u, black(0.72));
    }
    batch.rect(beat_num_x, y_line, beat_num_w * bar_prog, 1.6 * u, white(0.92));

    // Underline for third number (Sub-beat / Ticks, e.g. 320): represents beat progress
    let sub_num_x = 204. * u;
    let sub_num_w = 66. * u;
    if beat_prog > 0.005 {
        batch.rect(sub_num_x - 1.2 * u, y_line - 1.2 * u, sub_num_w * beat_prog + 2.4 * u, 4.0 * u, black(0.72));
    }
    batch.rect(sub_num_x, y_line, sub_num_w * beat_prog, 1.6 * u, white(0.92));

    // Horizontal beat rhythm dashes
    let layout = beat_dash_layout(canvas, usize::from(meter.numerator));
    let pulse = (-7.0 * beat_prog).exp();
    for i in 0..layout.beat_count {
        let left = layout.dash_start_x + i as f32 * (layout.dash_w + layout.dash_gap);
        let current = (i + 1) == usize::from(head.beat);
        if current {
            batch.rect(left - 1.2 * u, layout.y_line - 1.5 * u, layout.dash_w + 2.4 * u, 4.4 * u, black(0.72));
            let col = LinearRgba::new(
                1.0 + 0.4 * pulse,
                1.0 + 0.2 * pulse,
                1.0 + 0.3 * pulse,
                0.72 + 0.28 * pulse,
            );
            batch.rect(left, layout.y_line - 0.3 * u, layout.dash_w, 2.0 * u, col);
        } else {
            batch.rect(left - 1.0 * u, layout.y_line - 1.0 * u, layout.dash_w + 2.0 * u, 3.2 * u, black(0.62));
            batch.rect(left, layout.y_line, layout.dash_w, 1.2 * u, white(0.28));
        }
    }
    let thick = (4. * u).max(1.);
    batch.rect(0., h - thick, canvas.w, thick, white(0.09));
    let pct = if song.duration_sec > 0. {
        (head.sec / song.duration_sec).clamp(0., 1.) as f32
    } else {
        0.
    };
    batch.rect(0., h - thick, canvas.w * pct, thick, accent);
    layout
}

#[cfg(test)]
mod tests {
    use super::perc_track_metrics;

    #[test]
    fn percussion_track_list_uses_height_up_to_time_top_edge() {
        let (top1, step1, size1) = perc_track_metrics(1);
        assert_eq!(step1, 19.5);
        assert_eq!(size1, 16.0);
        assert!((top1 - 0.28 * size1 - 49.4).abs() < 1e-3);

        let (top2, step2, size2) = perc_track_metrics(2);
        assert_eq!(step2, 19.5);
        assert_eq!(size2, 16.0);
        let bottom2 = top2 - step2;
        assert!((bottom2 - 0.28 * size2 - 49.4).abs() < 1e-3);

        let (top8, step8, size8) = perc_track_metrics(8);
        assert_eq!(step8, 19.5);
        assert_eq!(size8, 16.0);
        assert!(top8 + 0.45 * size8 <= 205.6);
        let bottom8 = top8 - 7.0 * step8;
        assert!((bottom8 - 0.28 * size8 - 49.4).abs() < 1e-3);

        let (top11, step11, size11) = perc_track_metrics(11);
        assert!(step11 > 14.0 && step11 < 15.5, "step11={step11}");
        assert!(size11 > 12.2, "size11={size11}");
        let visual_top = top11 + 0.45 * size11;
        assert!((visual_top - 205.5).abs() < 0.25, "visual_top={visual_top}");
        let bottom11 = top11 - 10.0 * step11;
        assert!((bottom11 - 0.28 * size11 - 49.4).abs() < 1e-3);
    }

    #[test]
    fn script_runs_route_western_to_latin_and_cjk_to_cjk() {
        use super::split_script_runs;

        assert_eq!(
            split_script_runs("Far in the blue sky..."),
            vec![(false, "Far in the blue sky...")]
        );
        assert_eq!(split_script_runs("青空の彼方"), vec![(true, "青空の彼方")]);
        assert_eq!(split_script_runs("春 の 歌"), vec![(true, "春 の 歌")]);
        assert_eq!(split_script_runs("夏影"), vec![(true, "夏影")]);
        assert_eq!(
            split_script_runs("Nocturne 夜想曲 - Kashiwade"),
            vec![
                (false, "Nocturne "),
                (true, "夜想曲 "),
                (false, "- Kashiwade"),
            ]
        );
    }
}
