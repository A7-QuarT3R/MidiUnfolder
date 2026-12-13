use super::{Canvas, Playhead, Scene, hud::BeatDashLayout, piano_roll::Batch};
use crate::{
    config::{
        Config, DrumTier, PercussionSource, PercussionTriggerMode, PercussionWidthMode,
    },
    core::midi::{MidiSong, NoteEvent},
};
use anyhow::Result;
use bevy::prelude::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PercTrackInfo {
    pub label: String,
    pub color_index: usize,
    pub is_main_track: bool,
    pub hit_secs: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PercHit {
    pub track_slot: usize,
    pub bar: u64,
    pub bar_end_sec: f64,
    pub beat_dur_sec: f64,
    pub beat_idx: usize,
    pub onset_sec: f64,
    pub frac_start: f32,
    pub frac_end: f32,
    pub tier: DrumTier,
    pub velocity: u8,
}

#[derive(Resource, Debug, Default)]
pub(crate) struct PercussionIndex {
    pub tracks: Vec<PercTrackInfo>,
    pub hits: Vec<PercHit>,
}

struct LaneNote<'a> {
    note: &'a NoteEvent,
    start_q: f64,
    end_q: f64,
    onset_sec: f64,
}

impl PercussionIndex {
    pub fn build(main_song: &MidiSong, cfg: &Config) -> Result<Self> {
        let owned_song;
        let perc_song = match cfg.percussion.source {
            PercussionSource::Main => main_song,
            PercussionSource::Separate => {
                if cfg.percussion.midi.as_os_str().is_empty() {
                    return Ok(Self::default());
                }
                owned_song =
                    MidiSong::load_with_bpm(&cfg.percussion.midi, false, cfg.general.bpm)?
                        .into_without_ignored_tracks(&cfg.percussion.ignored_tracks, false);
                &owned_song
            }
        };
        Ok(Self::from_songs(main_song, perc_song, cfg))
    }

    pub fn from_songs(main_song: &MidiSong, perc_song: &MidiSong, cfg: &Config) -> Self {
        let mut lanes: BTreeMap<(usize, DrumTier), Vec<LaneNote<'_>>> = BTreeMap::new();
        for note in &perc_song.notes {
            let shape = cfg.percussion.effective_shape(note.track, note.channel);
            let Some(tier) = shape.resolve_tier(note.pitch) else {
                continue;
            };
            let (start_q, end_q, onset_sec) = match cfg.percussion.source {
                PercussionSource::Main => (note.start_beat, note.end_beat, note.start_sec),
                PercussionSource::Separate => (
                    main_song.timing.sec_to_quarter(note.start_sec),
                    main_song.timing.sec_to_quarter(note.end_sec),
                    note.start_sec,
                ),
            };
            lanes
                .entry((note.track, tier))
                .or_default()
                .push(LaneNote {
                    note,
                    start_q,
                    end_q: end_q.max(start_q + 1e-4),
                    onset_sec,
                });
        }

        let mut track_meta: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
        for ((track_idx, _), lane) in &lanes {
            let secs = track_meta.entry(*track_idx).or_default();
            for item in lane {
                secs.push(item.onset_sec);
            }
        }
        let main_effective_order: HashMap<usize, usize> = main_song
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_effective())
            .enumerate()
            .map(|(eff_idx, (track_idx, _))| (track_idx, eff_idx))
            .collect();
        let mut track_slot_by_idx = HashMap::new();
        let mut tracks = Vec::with_capacity(track_meta.len());
        for (perc_order, (track_idx, mut hit_secs)) in track_meta.into_iter().enumerate() {
            hit_secs.sort_by(f64::total_cmp);
            let slot = tracks.len();
            track_slot_by_idx.insert(track_idx, slot);
            let (label, color_index, is_main_track) = match cfg.percussion.source {
                PercussionSource::Main => {
                    let eff_idx = main_effective_order
                        .get(&track_idx)
                        .copied()
                        .unwrap_or(track_idx);
                    (format!("Track {:02}", eff_idx + 1), track_idx, true)
                }
                PercussionSource::Separate => {
                    (format!("Drum {:02}", perc_order + 1), perc_order, false)
                }
            };
            tracks.push(PercTrackInfo {
                label,
                color_index,
                is_main_track,
                hit_secs,
            });
        }

        let mut hits = Vec::new();
        for ((track_idx, tier), mut lane) in lanes {
            let track_slot = track_slot_by_idx[&track_idx];
            lane.sort_by(|a, b| a.start_q.total_cmp(&b.start_q));
            for i in 0..lane.len() {
                let item = &lane[i];
                let (bar, beat_1based, sub) = main_song.timing.sec_to_bbt(item.onset_sec);
                let meter = main_song.timing.meter_at_sec(item.onset_sec);
                let beat_q = meter.beat_quarters();
                let ticks_per_beat = (beat_q * 480.0).max(1.0);
                let bar_start_q = main_song.timing.bar_start_quarter(bar);
                let next_bar_q = main_song.timing.bar_start_quarter(bar.saturating_add(1));
                let bar_end_sec = main_song.timing.quarter_to_sec(next_bar_q);
                let beat_idx = usize::from(beat_1based.saturating_sub(1));
                let beat_start_q = bar_start_q + (beat_idx as f64) * beat_q;
                let beat_end_q = beat_start_q + beat_q;
                let beat_dur_sec = (main_song.timing.quarter_to_sec(beat_end_q)
                    - main_song.timing.quarter_to_sec(beat_start_q))
                .max(1e-4);

                let frac_start = (f64::from(sub) / ticks_per_beat).clamp(0.0, 0.92) as f32;

                match cfg.percussion.width_mode {
                    PercussionWidthMode::Rhythm => {
                        let next_q = lane[i + 1..]
                            .iter()
                            .find(|next| next.start_q > item.start_q + 1e-4)
                            .map(|next| next.start_q);
                        let span_end_q = next_q.unwrap_or(beat_end_q).min(beat_end_q);
                        let raw_end = ((span_end_q - beat_start_q) / beat_q).clamp(0.0, 1.0) as f32;
                        let frac_end = raw_end.max(frac_start + 0.08).min(1.0);
                        hits.push(PercHit {
                            track_slot,
                            bar,
                            bar_end_sec,
                            beat_dur_sec,
                            beat_idx,
                            onset_sec: item.onset_sec,
                            frac_start,
                            frac_end,
                            tier,
                            velocity: item.note.velocity,
                        });
                    }
                    PercussionWidthMode::Note => {
                        let end_q = item.end_q.min(next_bar_q);
                        let num_beats = usize::from(meter.numerator.max(1));
                        for b in beat_idx..num_beats {
                            let cur_start_q = bar_start_q + (b as f64) * beat_q;
                            let cur_end_q = cur_start_q + beat_q;
                            if end_q <= cur_start_q + 1e-5 {
                                break;
                            }
                            let f0 = if b == beat_idx { frac_start } else { 0.0 };
                            let raw_f1 =
                                ((end_q.min(cur_end_q) - cur_start_q) / beat_q).clamp(0.0, 1.0) as f32;
                            let f1 = raw_f1.max(f0 + 0.08).min(1.0);
                            hits.push(PercHit {
                                track_slot,
                                bar,
                                bar_end_sec,
                                beat_dur_sec,
                                beat_idx: b,
                                onset_sec: item.onset_sec,
                                frac_start: f0,
                                frac_end: f1,
                                tier,
                                velocity: item.note.velocity,
                            });
                        }
                    }
                }
            }
        }

        hits.sort_by(|a, b| {
            a.bar
                .cmp(&b.bar)
                .then_with(|| a.onset_sec.total_cmp(&b.onset_sec))
                .then_with(|| a.beat_idx.cmp(&b.beat_idx))
                .then_with(|| a.tier.cmp(&b.tier))
        });
        Self { tracks, hits }
    }

    pub fn hits_for_bar(&self, bar: u64) -> &[PercHit] {
        let start = self.hits.partition_point(|h| h.bar < bar);
        let end = self.hits.partition_point(|h| h.bar <= bar);
        &self.hits[start..end]
    }
}

pub(super) fn draw(
    batch: &mut Batch,
    canvas: &Canvas,
    scene: &Scene,
    index: &PercussionIndex,
    head: &Playhead,
    dash: BeatDashLayout,
) {
    let cfg = &scene.cfg;
    if index.hits.is_empty() {
        return;
    }

    let u = canvas.unit();
    let max_h = 48.0 * u;
    let base_bottom = dash.y_line - 6.0 * u;
    let region_top = base_bottom - max_h;
    let base_stroke = (cfg.percussion.stroke_width * u).max(0.8);

    let emerge_dur = f64::from(cfg.percussion.emerge_ms) / 1000.0;
    let anticipate_sec = match cfg.percussion.trigger_mode {
        PercussionTriggerMode::Onset => 0.0,
        PercussionTriggerMode::Anticipate => 0.080,
    };

    let mut draw_bar = |bar: u64| {
        for hit in index.hits_for_bar(bar) {
            if hit.beat_idx >= dash.beat_count {
                continue;
            }
            let effective_onset = (hit.onset_sec - anticipate_sec).max(0.0);
            if head.sec < effective_onset {
                continue;
            }

            let in_scale = if emerge_dur <= 1e-4 {
                1.0
            } else {
                let t_in = ((head.sec - effective_onset) / emerge_dur).clamp(0.0, 1.0) as f32;
                1.0 - (1.0 - t_in).powi(3)
            };

            let exit_dur = (f64::from(cfg.percussion.exit_ms) / 1000.0)
                .min(hit.beat_dur_sec * 0.42);
            let exit_end = hit.bar_end_sec - anticipate_sec;
            let exit_start = exit_end - exit_dur;
            let out_scale = if exit_dur <= 1e-4 || head.sec <= exit_start {
                1.0
            } else if head.sec >= exit_end {
                0.0
            } else {
                let t_out = ((head.sec - exit_start) / exit_dur).clamp(0.0, 1.0) as f32;
                (1.0 - t_out.powf(1.6)).max(0.0)
            };

            if out_scale <= 0.002 || in_scale <= 0.002 {
                continue;
            }

            let slot_left = dash.dash_start_x + hit.beat_idx as f32 * (dash.dash_w + dash.dash_gap);
            let full_left = slot_left + dash.dash_w * hit.frac_start;
            let full_w = (dash.dash_w * (hit.frac_end - hit.frac_start)).max(2.0 * u);

            let (center_norm, height_norm) = hit.tier.layout_norm();
            let center_y = region_top + max_h * center_norm;
            let full_h = max_h * height_norm;

            // Expand from left->right and vertically from center; exit collapses toward center while tucking inward.
            let mut draw_w = full_w * in_scale;
            let mut draw_left = full_left;
            let target_h = full_h * in_scale * out_scale;

            if out_scale < 1.0 {
                let tucked = draw_w * (0.35 + 0.65 * out_scale);
                draw_left += (draw_w - tucked) * 0.5;
                draw_w = tucked;
            }

            let vel_norm = (f32::from(hit.velocity) / 127.0).clamp(0.25, 1.0);
            let base_alpha = 0.48 + 0.44 * vel_norm;

            // Keep solid crisp velocity brightness above 0.9px; convert sub-pixel collapse tail to coverage.
            let min_subpixel = (0.9 * u).max(0.8);
            let (draw_h, alpha) = if target_h >= min_subpixel {
                (target_h, base_alpha)
            } else {
                (min_subpixel, base_alpha * (target_h / min_subpixel))
            };
            if alpha <= 0.01 || draw_w <= 0.2 {
                continue;
            }

            let track_col = scene.perc_track_color(&index.tracks[hit.track_slot]);
            let shadow_col = LinearRgba::new(0.0, 0.0, 0.0, (alpha * 0.72).clamp(0.25, 0.72));
            batch.outline(
                draw_left - 0.8 * u,
                center_y - draw_h * 0.5 - 0.8 * u,
                draw_w + 1.6 * u,
                draw_h + 1.6 * u,
                base_stroke + 1.8 * u,
                shadow_col,
            );
            let col = LinearRgba::new(track_col.red, track_col.green, track_col.blue, alpha);
            batch.outline(draw_left, center_y - draw_h * 0.5, draw_w, draw_h, base_stroke, col);
        }
    };

    draw_bar(head.bar);
    // In anticipate mode, allow next bar's Beat 1 to start appearing ~80ms ahead right as previous bar clears.
    if anticipate_sec > 0.0 {
        draw_bar(head.bar.saturating_add(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DEFAULT_TOML, DrumShape, Overrides};

    fn base_cfg() -> Config {
        Config::from_toml(DEFAULT_TOML, std::path::Path::new(""), Overrides::default()).unwrap()
    }

    fn test_song(notes: Vec<NoteEvent>) -> MidiSong {
        let mut song =
            MidiSong::parse(include_bytes!("../../tests/fixtures/meter-pedal.mid"), false).unwrap();
        song.notes = notes;
        song
    }

    fn note(id: usize, track: usize, channel: u8, pitch: u8, start_beat: f64, end_beat: f64, timing: &crate::core::timing::TimingMap) -> NoteEvent {
        NoteEvent {
            id,
            track,
            channel,
            pitch,
            velocity: 100,
            start_sec: timing.quarter_to_sec(start_beat),
            end_sec: timing.quarter_to_sec(end_beat),
            sustained_end_sec: timing.quarter_to_sec(end_beat),
            start_beat,
            end_beat,
        }
    }

    #[test]
    fn rhythm_width_splits_beat_by_lane_and_respects_gm_auto_tiers() {
        let tmpl = test_song(vec![]);
        let t = &tmpl.timing;
        // Bar 1 of the fixture is 4/4 (beat_quarters = 1.0).
        // Put two Kick hits on track 0 ch9 in Beat 1 (at 0.00 and 0.50 quarter = 0.0 and 0.5 of beat 1)
        // and one Hi-Hat hit on track 1 ch9 spanning full Beat 1 (at 0.00 quarter).
        let song = test_song(vec![
            note(0, 0, 9, 36, 0.00, 0.05, t),
            note(1, 0, 9, 36, 0.50, 0.55, t),
            note(2, 1, 9, 42, 0.00, 0.05, t),
        ]);
        let cfg = base_cfg();
        let idx = PercussionIndex::from_songs(&song, &song, &cfg);
        let hits = idx.hits_for_bar(1);
        assert_eq!(hits.len(), 3);
        assert_eq!(idx.tracks.len(), 2);
        assert_eq!(idx.tracks[0].color_index, 0);
        assert_eq!(idx.tracks[1].color_index, 1);
        assert!(idx.tracks[0].is_main_track);

        let kicks: Vec<_> = hits.iter().filter(|h| h.tier == DrumTier::Full).collect();
        assert_eq!(kicks.len(), 2);
        assert_eq!(kicks[0].track_slot, 0);
        assert!((kicks[0].frac_start - 0.0).abs() < 1e-4);
        assert!((kicks[0].frac_end - 0.5).abs() < 1e-4);
        assert!((kicks[1].frac_start - 0.5).abs() < 1e-4);
        assert!((kicks[1].frac_end - 1.0).abs() < 1e-4);

        // Hi-Hat on track 1 (Mid tier) keeps its own independent lane width across full beat 1
        let hats: Vec<_> = hits.iter().filter(|h| h.tier == DrumTier::Mid).collect();
        assert_eq!(hats.len(), 1);
        assert_eq!(hats[0].track_slot, 1);
        assert!((hats[0].frac_start - 0.0).abs() < 1e-4);
        assert!((hats[0].frac_end - 1.0).abs() < 1e-4);
    }

    #[test]
    fn explicit_track_shape_and_note_width_mode_work_for_non_ch10_tracks() {
        let tmpl = test_song(vec![]);
        let t = &tmpl.timing;
        // Non-channel-10 track 2 (1-based Track 03) mapped explicitly to Slim with strict note duration mode.
        let song = test_song(vec![note(0, 2, 0, 60, 0.00, 0.25, t)]);
        let mut cfg = base_cfg();
        cfg.percussion.width_mode = PercussionWidthMode::Note;
        cfg.percussion.set_track_shape(2, DrumShape::Slim, false);

        let idx = PercussionIndex::from_songs(&song, &song, &cfg);
        let hits = idx.hits_for_bar(1);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].tier, DrumTier::Slim);
        // 0.25 quarter / 1.0 beat_quarters = 0.25 beat width
        assert!((hits[0].frac_start - 0.0).abs() < 1e-4);
        assert!((hits[0].frac_end - 0.25).abs() < 1e-4);

        // Separate drum MIDI labels tracks as Drum 01 / Drum 02 and assigns cyclic palette indices.
        cfg.percussion.source = PercussionSource::Separate;
        cfg.percussion.set_track_shape(0, DrumShape::Full, false);
        let sep_song = test_song(vec![
            note(0, 0, 0, 36, 0.0, 0.2, t),
            note(1, 2, 0, 60, 0.5, 0.7, t),
        ]);
        let sep_idx = PercussionIndex::from_songs(&song, &sep_song, &cfg);
        assert_eq!(sep_idx.tracks.len(), 2);
        assert_eq!(sep_idx.tracks[0].label, "Drum 01");
        assert_eq!(sep_idx.tracks[1].label, "Drum 02");
        assert!(!sep_idx.tracks[0].is_main_track);
        assert_eq!((sep_idx.tracks[0].color_index, sep_idx.tracks[1].color_index), (0, 1));
    }
}
