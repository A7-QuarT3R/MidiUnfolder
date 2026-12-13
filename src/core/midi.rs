use super::chord::{ChordEstimate, estimate_mask, note_name};
use super::timing::{Meter, TimingMap};
use anyhow::{Context, Result, bail, ensure};
use midly::{Format, MetaMessage, MidiMessage, SmfBytemap, TrackEventKind};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::Path,
};

#[derive(Clone, Debug)]
pub struct NoteEvent {
    pub id: usize,
    /// File track and channel are zero-based. Channel 10 is index 9.
    pub track: usize,
    pub channel: u8,
    pub pitch: u8,
    pub velocity: u8,
    pub start_sec: f64,
    pub end_sec: f64,
    pub sustained_end_sec: f64,
    /// Continuous, zero-based MIDI quarter notes. end_beat is the key release.
    pub start_beat: f64,
    pub end_beat: f64,
}

#[derive(Clone, Debug)]
pub struct RawEvent {
    pub tick: u64,
    pub sec: f64,
    pub track: usize,
    pub port: u8,
    pub midi: Option<(u8, MidiMessage)>,
    /// Exact event bytes after the delta, including the original running-status encoding.
    pub bytes: Box<[u8]>,
}

impl RawEvent {
    pub fn label(&self) -> String {
        use MidiMessage::*;
        match self.midi.map(|(_, m)| m) {
            Some(NoteOn { key, vel }) if vel.as_int() > 0 => {
                format!("Note: {} Vel: {}", note_name(key.as_int()), vel.as_int())
            }
            Some(NoteOn { key, .. } | NoteOff { key, .. }) => {
                format!("Off: {}", note_name(key.as_int()))
            }
            Some(Controller { controller, value }) => {
                format!("CC: {} Val: {}", controller.as_int(), value.as_int())
            }
            Some(ProgramChange { program }) => format!("Program: {}", program.as_int()),
            Some(Aftertouch { key, vel }) => format!(
                "Pressure: {} Val: {}",
                note_name(key.as_int()),
                vel.as_int()
            ),
            Some(ChannelAftertouch { vel }) => format!("Channel Pressure: {}", vel.as_int()),
            Some(PitchBend { bend }) => format!("Pitch Bend: {}", bend.as_int()),
            None => match self.bytes.first() {
                Some(0xff) => format!("Meta: {:02X}", self.bytes.get(1).copied().unwrap_or(0)),
                Some(0xf0) => format!("SysEx: {} bytes", self.bytes.len()),
                _ => format!("Escape: {} bytes", self.bytes.len()),
            },
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TrackInfo {
    pub name: String,
    pub event_count: usize,
    pub note_count: usize,
    pub ch10_note_count: usize,
    /// Indices into the merged event stream, in time order, for HUD activity.
    pub log_indices: Vec<usize>,
}

impl TrackInfo {
    pub fn is_effective(&self) -> bool {
        !self.log_indices.is_empty()
    }

    pub fn is_ch10_only(&self) -> bool {
        self.note_count > 0 && self.ch10_note_count == self.note_count
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub played: usize,
    pub total: usize,
}
impl Count {
    pub fn percent(self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            100.0 * self.played as f64 / self.total as f64
        }
    }
}

#[derive(Debug)]
pub struct Progress {
    pub notes: Count,
    pub events: Count,
}

#[derive(Debug, Default)]
struct ChannelNotes {
    down: HashMap<u8, VecDeque<usize>>,
    pedal: bool,
    held: Vec<usize>,
}

impl ChannelNotes {
    fn release(&mut self, id: usize, sec: f64, quarter: f64, notes: &mut [NoteEvent]) {
        let note = &mut notes[id];
        note.end_sec = sec;
        note.end_beat = quarter;
        if self.pedal {
            self.held.push(id);
        } else {
            note.sustained_end_sec = sec;
        }
    }

    fn note_off(&mut self, track: usize, key: u8, sec: f64, quarter: f64, notes: &mut [NoteEvent]) {
        let Some(queue) = self.down.get_mut(&key) else {
            return;
        };
        // Prefer the voice's own track; files may also send Note Off from a control track.
        let index = queue
            .iter()
            .position(|&id| notes[id].track == track)
            .unwrap_or(0);
        if let Some(id) = queue.remove(index) {
            self.release(id, sec, quarter, notes);
        }
    }

    fn set_pedal(&mut self, pressed: bool, sec: f64, notes: &mut [NoteEvent]) {
        self.pedal = pressed;
        if !pressed {
            for id in self.held.drain(..) {
                notes[id].sustained_end_sec = sec;
            }
        }
    }

    fn all_notes_off(&mut self, sec: f64, quarter: f64, notes: &mut [NoteEvent]) {
        for id in std::mem::take(&mut self.down).into_values().flatten() {
            self.release(id, sec, quarter, notes);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    start: f64,
    end: f64,
}

#[derive(Clone, Debug)]
pub struct MidiSong {
    pub format: u8,
    pub timing: TimingMap,
    pub notes: Vec<NoteEvent>,
    pub events: Vec<RawEvent>,
    pub tracks: Vec<TrackInfo>,
    pub end_tick: u64,
    pub duration_sec: f64,
    pub pitch_range: Option<(u8, u8)>,
    // Union of sounding intervals per pitched MIDI key, independent of track or octave doubling.
    sounding: [Vec<Span>; 128],
}

impl MidiSong {
    pub fn load(path: &Path, ignore_percussion_ch10: bool) -> Result<Self> {
        Self::load_with_bpm(path, ignore_percussion_ch10, None)
    }

    pub fn load_with_bpm(
        path: &Path,
        ignore_percussion_ch10: bool,
        bpm_override: Option<f64>,
    ) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read MIDI {}", path.display()))?;
        Self::parse_with_bpm(&bytes, ignore_percussion_ch10, bpm_override)
            .with_context(|| format!("parse MIDI {}", path.display()))
    }

    pub fn parse(bytes: &[u8], ignore_percussion_ch10: bool) -> Result<Self> {
        Self::parse_with_bpm(bytes, ignore_percussion_ch10, None)
    }

    pub fn parse_with_bpm(
        bytes: &[u8],
        ignore_percussion_ch10: bool,
        bpm_override: Option<f64>,
    ) -> Result<Self> {
        let smf = SmfBytemap::parse(bytes).context("invalid Standard MIDI File")?;
        let format = match smf.header.format {
            Format::SingleTrack => 0,
            Format::Parallel => 1,
            Format::Sequential => {
                bail!("SMF format 2 contains independent songs. Supply a format 0 or 1 file")
            }
        };
        ensure!(!smf.tracks.is_empty(), "MIDI contains no tracks");
        let mut tempos = Vec::new();
        let mut meters = Vec::new();
        let mut tracks = Vec::new();
        let mut events = Vec::new();
        for (track, stream) in smf.tracks.into_iter().enumerate() {
            let mut info = TrackInfo {
                event_count: stream.len(),
                ..Default::default()
            };
            let mut tick = 0_u64;
            let mut port = 0;
            for (raw, event) in stream {
                tick = tick
                    .checked_add(u64::from(event.delta.as_int()))
                    .context("MIDI tick overflow")?;
                let mut midi = None;
                match event.kind {
                    TrackEventKind::Meta(MetaMessage::Tempo(us)) => {
                        tempos.push((tick, us.as_int()))
                    }
                    TrackEventKind::Meta(MetaMessage::TimeSignature(n, d, _, bb)) => meters.push((
                        tick,
                        Meter::from_smf(n, d, bb)
                            .with_context(|| format!("track {} tick {tick}", track + 1))?,
                    )),
                    TrackEventKind::Meta(MetaMessage::TrackName(name)) if info.name.is_empty() => {
                        info.name = String::from_utf8_lossy(name).into_owned()
                    }
                    TrackEventKind::Meta(MetaMessage::MidiPort(id)) => port = id.as_int(),
                    TrackEventKind::Midi { channel, message } => {
                        midi = Some((channel.as_int(), message))
                    }
                    _ => {}
                }
                events.push(RawEvent {
                    tick,
                    sec: 0.0,
                    track,
                    port,
                    midi,
                    bytes: raw.into(),
                });
            }
            tracks.push(info);
        }
        if let Some(target_bpm) = bpm_override {
            ensure!(
                target_bpm > 0.0 && target_bpm.is_finite(),
                "BPM must be positive and finite"
            );
            let target_us = (60_000_000.0 / target_bpm).round() as u32;
            if tempos.is_empty() {
                tempos.push((0, target_us));
            } else if tempos.len() == 1 {
                tempos[0].1 = target_us;
            } else {
                let base_us = tempos[0].1 as f64;
                let scale = target_us as f64 / base_us;
                for t in &mut tempos {
                    t.1 = ((t.1 as f64) * scale).round() as u32;
                }
            }
        }
        let timing = TimingMap::new(smf.header.timing, tempos, meters)?;
        events.sort_by_key(|e| e.tick); // Stable ties retain track order and in-track event order.
        let raw_end_tick = events.last().map_or(0, |e| e.tick);
        let raw_duration_sec = timing.tick_to_sec(raw_end_tick);
        let raw_end_quarter = timing.tick_to_quarter(raw_end_tick);
        let mut channels: HashMap<(u8, u8), ChannelNotes> = HashMap::new();
        let mut notes = Vec::new();
        let mut pitch_range: Option<(u8, u8)> = None;
        for e in events.iter_mut() {
            e.sec = timing.tick_to_sec(e.tick);
            let Some((channel, message)) = e.midi else {
                continue;
            };
            let state = channels.entry((e.port, channel)).or_default();
            let q = timing.tick_to_quarter(e.tick);
            match message {
                MidiMessage::NoteOn { key, vel } if vel.as_int() != 0 => {
                    let pitch = key.as_int();
                    let id = notes.len();
                    state.down.entry(pitch).or_default().push_back(id);
                    // An unmatched Note On or an unreleased pedal ends at the common song end.
                    notes.push(NoteEvent {
                        id,
                        track: e.track,
                        channel,
                        pitch,
                        velocity: vel.as_int(),
                        start_sec: e.sec,
                        end_sec: raw_duration_sec,
                        sustained_end_sec: raw_duration_sec,
                        start_beat: q,
                        end_beat: raw_end_quarter,
                    });
                    tracks[e.track].note_count += 1;
                    if channel == 9 {
                        tracks[e.track].ch10_note_count += 1;
                    }
                    if channel != 9 || !ignore_percussion_ch10 {
                        let (lo, hi) = pitch_range.get_or_insert((pitch, pitch));
                        *lo = (*lo).min(pitch);
                        *hi = (*hi).max(pitch);
                    }
                }
                MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                    state.note_off(e.track, key.as_int(), e.sec, q, &mut notes)
                }
                MidiMessage::Controller { controller, value } => match controller.as_int() {
                    64 => state.set_pedal(value.as_int() >= 64, e.sec, &mut notes),
                    121 => state.set_pedal(false, e.sec, &mut notes),
                    123 => state.all_notes_off(e.sec, q, &mut notes),
                    120 => {
                        let pedal = state.pedal;
                        state.set_pedal(false, e.sec, &mut notes);
                        state.all_notes_off(e.sec, q, &mut notes);
                        state.pedal = pedal;
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        let max_note_sec = notes
            .iter()
            .map(|n| n.sustained_end_sec.max(n.end_sec))
            .fold(0.0f64, f64::max);
        let end_tick = if max_note_sec > 0.0 {
            let (bar, _, _) = timing.sec_to_bbt(max_note_sec);
            let padded_quarter = timing.bar_start_quarter(bar + 2);
            let padded_sec = timing.quarter_to_sec(padded_quarter);
            let padded_tick = timing.sec_to_tick(padded_sec);
            if raw_end_tick > padded_tick {
                padded_tick.min(raw_end_tick)
            } else {
                raw_end_tick
            }
        } else {
            raw_end_tick
        };
        let duration_sec = timing.tick_to_sec(end_tick);
        let end_quarter = timing.tick_to_quarter(end_tick);
        events.retain(|e| e.tick <= end_tick);
        for t in &mut tracks {
            t.log_indices.clear();
        }
        for (index, e) in events.iter().enumerate() {
            if e.midi.is_some() || e.bytes.first().is_some_and(|b| matches!(b, 0xf0 | 0xf7)) {
                tracks[e.track].log_indices.push(index);
            }
        }
        for n in &mut notes {
            if n.end_sec > duration_sec {
                n.end_sec = duration_sec;
                n.end_beat = end_quarter;
            }
            if n.sustained_end_sec > duration_sec {
                n.sustained_end_sec = duration_sec;
            }
        }
        let mut sounding: [Vec<Span>; 128] = std::array::from_fn(|_| Vec::new());
        for n in &notes {
            if n.channel == 9 || n.start_sec >= n.sustained_end_sec {
                continue;
            }
            let spans = &mut sounding[usize::from(n.pitch)];
            if let Some(last) = spans.last_mut().filter(|p| p.end >= n.start_sec) {
                last.end = last.end.max(n.sustained_end_sec);
            } else {
                spans.push(Span {
                    start: n.start_sec,
                    end: n.sustained_end_sec,
                });
            }
        }
        Ok(Self {
            format,
            timing,
            notes,
            events,
            tracks,
            end_tick,
            duration_sec,
            pitch_range,
            sounding,
        })
    }

    pub fn progress_at(&self, sec: f64) -> Progress {
        Progress {
            notes: Count {
                played: self.notes.partition_point(|n| n.start_sec <= sec),
                total: self.notes.len(),
            },
            events: Count {
                played: self.events.partition_point(|e| e.sec <= sec),
                total: self.events.len(),
            },
        }
    }

    /// At most `limit` log entries, oldest first. The time cutoff is inclusive.
    pub fn recent_events(
        &self,
        track: usize,
        sec: f64,
        limit: usize,
    ) -> impl Iterator<Item = &RawEvent> {
        let indices = self
            .tracks
            .get(track)
            .map_or(&[][..], |t| t.log_indices.as_slice());
        let end = indices.partition_point(|&i| self.events[i].sec <= sec);
        indices[end.saturating_sub(limit)..end]
            .iter()
            .map(|&i| &self.events[i])
    }

    /// Notes whose onsets fall in the half-open page interval [start, end).
    pub fn notes_starting_in(&self, start: f64, end: f64) -> &[NoteEvent] {
        let first = self.notes.partition_point(|n| n.start_sec < start);
        let last = self.notes.partition_point(|n| n.start_sec < end);
        &self.notes[first..last.max(first)]
    }

    /// The lookback is causal. A currently sounding bass takes precedence over a released bass.
    pub fn chord_at(&self, sec: f64, window_ms: u32) -> ChordEstimate {
        let since = sec - f64::from(window_ms) / 1_000.0;
        let mut pcs = 0;
        let mut bass_now = None;
        let mut bass_recent = None;
        for (pitch, spans) in self.sounding.iter().enumerate() {
            let end = spans.partition_point(|p| p.start <= sec);
            if let Some(span) = spans[..end].last().filter(|span| span.end > since) {
                let pc = (pitch % 12) as u8;
                pcs |= 1 << pc;
                bass_recent.get_or_insert(pc);
                if span.end > sec {
                    bass_now.get_or_insert(pc);
                }
            }
        }
        estimate_mask(pcs, bass_now.or(bass_recent))
    }

    /// Consumes `self`, returning `self` untouched without cloning when no tracks are excluded.
    pub fn into_without_ignored_tracks(
        self,
        ignored_1based: &[usize],
        ignore_percussion_ch10: bool,
    ) -> Self {
        if ignored_1based.iter().all(|&n| n == 0) {
            return self;
        }
        self.without_ignored_tracks(ignored_1based, ignore_percussion_ch10)
    }

    /// Returns a filtered copy retaining track vector indices while excluding all notes and
    /// events on discarded 1-based tracks. Tempo/meter timing and duration remain unchanged.
    pub fn without_ignored_tracks(
        &self,
        ignored_1based: &[usize],
        ignore_percussion_ch10: bool,
    ) -> Self {
        if ignored_1based.is_empty() {
            return self.clone();
        }
        let ignored: HashSet<usize> = ignored_1based
            .iter()
            .filter_map(|&n| n.checked_sub(1))
            .collect();
        if ignored.is_empty() {
            return self.clone();
        }

        let mut notes: Vec<NoteEvent> = self
            .notes
            .iter()
            .filter(|n| !ignored.contains(&n.track))
            .cloned()
            .collect();
        for (idx, n) in notes.iter_mut().enumerate() {
            n.id = idx;
        }

        let events: Vec<RawEvent> = self
            .events
            .iter()
            .filter(|e| !ignored.contains(&e.track))
            .cloned()
            .collect();

        let mut tracks = self.tracks.clone();
        for (idx, t) in tracks.iter_mut().enumerate() {
            t.log_indices.clear();
            if ignored.contains(&idx) {
                t.note_count = 0;
                t.ch10_note_count = 0;
            }
        }
        for (index, e) in events.iter().enumerate() {
            if e.midi.is_some() || e.bytes.first().is_some_and(|b| matches!(b, 0xf0 | 0xf7)) {
                tracks[e.track].log_indices.push(index);
            }
        }

        let mut pitch_range: Option<(u8, u8)> = None;
        let mut sounding: [Vec<Span>; 128] = std::array::from_fn(|_| Vec::new());
        for n in &notes {
            if n.channel != 9 || !ignore_percussion_ch10 {
                let (lo, hi) = pitch_range.get_or_insert((n.pitch, n.pitch));
                *lo = (*lo).min(n.pitch);
                *hi = (*hi).max(n.pitch);
            }
            if n.channel == 9 || n.start_sec >= n.sustained_end_sec {
                continue;
            }
            let spans = &mut sounding[usize::from(n.pitch)];
            if let Some(last) = spans.last_mut().filter(|p| p.end >= n.start_sec) {
                last.end = last.end.max(n.sustained_end_sec);
            } else {
                spans.push(Span {
                    start: n.start_sec,
                    end: n.sustained_end_sec,
                });
            }
        }

        Self {
            format: self.format,
            timing: self.timing.clone(),
            notes,
            events,
            tracks,
            end_tick: self.end_tick,
            duration_sec: self.duration_sec,
            pitch_range,
            sounding,
        }
    }

    pub fn track_summaries(&self) -> Vec<TrackSummary> {
        let mut pitch_sets: Vec<HashSet<u8>> = vec![HashSet::new(); self.tracks.len()];
        let mut ranges: Vec<Option<(u8, u8)>> = vec![None; self.tracks.len()];
        let mut ch10_flags = vec![false; self.tracks.len()];

        for n in &self.notes {
            if n.track >= self.tracks.len() {
                continue;
            }
            pitch_sets[n.track].insert(n.pitch);
            let (lo, hi) = ranges[n.track].get_or_insert((n.pitch, n.pitch));
            *lo = (*lo).min(n.pitch);
            *hi = (*hi).max(n.pitch);
            if n.channel == 9 {
                ch10_flags[n.track] = true;
            }
        }

        self.tracks
            .iter()
            .enumerate()
            .map(|(track, info)| TrackSummary {
                track,
                note_count: info.note_count,
                pitch_range: ranges[track],
                distinct_pitches: pitch_sets[track].len(),
                has_ch10: ch10_flags[track],
            })
            .collect()
    }

    /// Analyzes duplicate / layered tracks strictly within two separate groups:
    /// - Percussion group (`percussive_flags[t] || is_ch10_only()`): checks both exact
    ///   `(onset, pitch)` overlap and same-beat `RhythmLayer` onset stacking.
    /// - Melodic group (all other tracks): compares strictly against other melodic tracks
    ///   by `(onset, pitch)` so drums and bass never cross-match even on shared rhythms/pitches.
    pub fn detect_duplicate_tracks(
        &self,
        percussive_flags: &[bool],
        threshold: f32,
    ) -> HashMap<usize, TrackDuplicateMatch> {
        let threshold = threshold.clamp(0.5, 1.0);
        let n_tracks = self.tracks.len();
        let mut pitched: Vec<Vec<(i64, u8)>> = vec![Vec::new(); n_tracks];
        let mut pitched_sets: Vec<HashSet<(i64, u8)>> = vec![HashSet::new(); n_tracks];
        let mut onset_sets: Vec<HashSet<i64>> = vec![HashSet::new(); n_tracks];

        for n in &self.notes {
            if n.track >= n_tracks {
                continue;
            }
            // Quantize to 1/32 quarter note (~15 MIDI ticks) to tolerate minor humanization.
            let q32 = (n.start_beat * 32.0).round() as i64;
            pitched[n.track].push((q32, n.pitch));
            pitched_sets[n.track].insert((q32, n.pitch));
            onset_sets[n.track].insert(q32);
        }

        let is_perc_group = |t: usize| -> bool {
            percussive_flags.get(t).copied().unwrap_or(false) || self.tracks[t].is_ch10_only()
        };

        let mut matches: HashMap<usize, TrackDuplicateMatch> = HashMap::new();
        for group_is_perc in [false, true] {
            // Visit richest tracks first within this group so supersets stay masters without cycles.
            let mut order: Vec<usize> = (0..n_tracks)
                .filter(|&t| !pitched[t].is_empty() && is_perc_group(t) == group_is_perc)
                .collect();
            order.sort_by_key(|&t| (Reverse(self.tracks[t].note_count), t));

            let mut masters: Vec<usize> = Vec::with_capacity(order.len());
            for track in order {
                let events = &pitched[track];
                let denom = events.len() as f32;
                let mut best: Option<(usize, f32, OverlapKind)> = None;

                for &master in &masters {
                    let target_pitched = &pitched_sets[master];
                    let hit_pitched = events
                        .iter()
                        .filter(|&&(q, p)| {
                            target_pitched.contains(&(q, p))
                                || target_pitched.contains(&(q - 1, p))
                                || target_pitched.contains(&(q + 1, p))
                        })
                        .count();
                    let ratio_pitched = hit_pitched as f32 / denom;
                    let mut cand = (ratio_pitched, OverlapKind::PitchAndRhythm);

                    // Rhythm-only matching applies only inside the percussion group where
                    // different MIDI pitches (e.g. C4 vs C1 Kick layers) share identical beats.
                    if group_is_perc {
                        let target_onsets = &onset_sets[master];
                        let hit_rhythm = events
                            .iter()
                            .filter(|&&(q, _)| {
                                target_onsets.contains(&q)
                                    || target_onsets.contains(&(q - 1))
                                    || target_onsets.contains(&(q + 1))
                            })
                            .count();
                        let ratio_rhythm = hit_rhythm as f32 / denom;
                        if ratio_rhythm > cand.0 + 0.01 {
                            cand = (ratio_rhythm, OverlapKind::RhythmLayer);
                        }
                    }

                    if cand.0 >= threshold
                        && best.as_ref().is_none_or(|b| cand.0 > b.1 + 1e-4)
                    {
                        best = Some((master, cand.0, cand.1));
                    }
                }

                if let Some((master, overlap_ratio, kind)) = best {
                    matches.insert(
                        track,
                        TrackDuplicateMatch {
                            track,
                            matches_track: master,
                            overlap_ratio: overlap_ratio.clamp(0.0, 1.0),
                            kind,
                        },
                    );
                } else {
                    masters.push(track);
                }
            }
        }
        matches
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlapKind {
    PitchAndRhythm,
    RhythmLayer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrackDuplicateMatch {
    pub track: usize,
    pub matches_track: usize,
    pub overlap_ratio: f32,
    pub kind: OverlapKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackSummary {
    pub track: usize,
    pub note_count: usize,
    pub pitch_range: Option<(u8, u8)>,
    pub distinct_pitches: usize,
    pub has_ch10: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smf_from_tracks(tracks: Vec<Vec<(u32, u8, u8, u32)>>) -> Vec<u8> {
        let mut out = Vec::new();
        // MThd: format 1, ntrks, 480 PPQ
        out.extend_from_slice(b"MThd\x00\x00\x00\x06\x00\x01");
        out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        out.extend_from_slice(&480u16.to_be_bytes());

        let write_vlq = |buf: &mut Vec<u8>, mut v: u32| {
            let mut bytes = [0u8; 5];
            let mut n = 0usize;
            bytes[n] = (v & 0x7F) as u8;
            n += 1;
            while v >= 0x80 {
                v >>= 7;
                bytes[n] = ((v & 0x7F) as u8) | 0x80;
                n += 1;
            }
            for i in (0..n).rev() {
                buf.push(bytes[i]);
            }
        };

        for tr in tracks {
            let mut body = Vec::new();
            let mut evs: Vec<(u32, [u8; 3])> = Vec::new();
            for (start, ch, pitch, dur) in tr {
                evs.push((start, [0x90 | (ch & 0x0F), pitch, 100]));
                evs.push((start + dur, [0x80 | (ch & 0x0F), pitch, 0]));
            }
            evs.sort_by_key(|e| e.0);
            let mut last = 0u32;
            for (t, bytes) in evs {
                write_vlq(&mut body, t - last);
                body.extend_from_slice(&bytes);
                last = t;
            }
            body.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);
            out.extend_from_slice(b"MTrk");
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(&body);
        }
        out
    }

    #[test]
    fn exclude_tracks_drops_duplicate_layers_and_preserves_track_indices() {
        // Track 0: Kick on C4 (0, 480, 960, 1440)
        // Track 1: Kick Layer 2 on C2 (0, 480, 960, 1440) -> rhythm duplicate
        // Track 2: Lead C-E-G triad
        // Track 3: Layered Pluck copying 100% of Lead
        let raw = smf_from_tracks(vec![
            vec![(0, 0, 60, 120), (480, 0, 60, 120), (960, 0, 60, 120), (1440, 0, 60, 120)],
            vec![(0, 0, 36, 120), (480, 0, 36, 120), (960, 0, 36, 120), (1440, 0, 36, 120)],
            vec![(0, 0, 60, 480), (0, 0, 64, 480), (0, 0, 67, 480)],
            vec![(0, 0, 60, 480), (0, 0, 64, 480), (0, 0, 67, 480)],
        ]);
        let song = MidiSong::parse(&raw, true).unwrap();
        let dups = song.detect_duplicate_tracks(&[true, true, false, false], 0.85);
        assert_eq!(dups.len(), 2);
        assert_eq!(dups[&1].matches_track, 0);
        assert_eq!(dups[&1].kind, OverlapKind::RhythmLayer);
        assert_eq!(dups[&3].matches_track, 2);
        assert_eq!(dups[&3].kind, OverlapKind::PitchAndRhythm);

        let filtered = song.without_ignored_tracks(&[2, 4], true);
        assert_eq!(filtered.tracks.len(), 4);
        assert_eq!(filtered.notes.len(), 7);
        assert!(!filtered.tracks[1].is_effective());
        assert!(!filtered.tracks[3].is_effective());
        assert!(filtered.tracks[0].is_effective());
        assert!(filtered.tracks[2].is_effective());
        assert_eq!(filtered.progress_at(0.1).notes.total, 7);
    }

    #[test]
    fn duplicate_detection_keeps_drum_and_bass_groups_strictly_isolated() {
        // Track 0 (Drum Kick, C4 on beats 1..4)
        // Track 1 (Melodic Sub-Bass hitting SAME C4 or C2 on beats 1..4) -> MUST NOT match Track 0!
        // Track 2 (Melodic Midbass-Low G1 on beats 1..4) -> octave layer MUST NOT falsely rhythm-match Sub-Bass!
        // Track 3 (Melodic Sub-Bass copy C4 on beats 1..4) -> MUST match Track 1 (PitchAndRhythm)!
        // Track 4 (Drum Kick Layer 2 on C1 hitting beats 1..4) -> MUST match Track 0 (RhythmLayer)!
        let raw = smf_from_tracks(vec![
            vec![(0, 0, 60, 120), (480, 0, 60, 120), (960, 0, 60, 120), (1440, 0, 60, 120)],
            vec![(0, 0, 60, 240), (480, 0, 60, 240), (960, 0, 60, 240), (1440, 0, 60, 240)],
            vec![(0, 0, 31, 240), (480, 0, 31, 240), (960, 0, 31, 240), (1440, 0, 31, 240)],
            vec![(0, 0, 60, 240), (480, 0, 60, 240), (960, 0, 60, 240), (1440, 0, 60, 240)],
            vec![(0, 0, 36, 120), (480, 0, 36, 120), (960, 0, 36, 120), (1440, 0, 36, 120)],
        ]);
        let song = MidiSong::parse(&raw, true).unwrap();
        let dups = song.detect_duplicate_tracks(&[true, false, false, false, true], 0.85);
        assert_eq!(dups.len(), 2, "unexpected matches: {dups:?}");
        assert_eq!(dups[&4].matches_track, 0);
        assert_eq!(dups[&4].kind, OverlapKind::RhythmLayer);
        assert_eq!(dups[&3].matches_track, 1);
        assert_eq!(dups[&3].kind, OverlapKind::PitchAndRhythm);
        assert!(!dups.contains_key(&1), "bass must never match drum kick");
        assert!(!dups.contains_key(&2), "octave bass must stay distinct from C4 bass");
    }
}
