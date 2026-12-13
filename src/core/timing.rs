//! Tempo is measured per MIDI quarter note. The notated beat depends on the meter.
use anyhow::{Result, ensure};
use midly::{Fps, Timing};
use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meter {
    pub numerator: u8,
    pub denominator: u32,
    pub thirty_seconds_per_quarter: u8,
}

impl Meter {
    pub fn from_smf(numerator: u8, exponent: u8, thirty_seconds: u8) -> Result<Self> {
        ensure!(
            numerator != 0 && thirty_seconds != 0,
            "invalid zero in MIDI time signature"
        );
        let denominator = 1_u32.checked_shl(u32::from(exponent)).ok_or_else(|| {
            anyhow::anyhow!("time signature denominator 2^{exponent} exceeds u32")
        })?;
        Ok(Self {
            numerator,
            denominator,
            thirty_seconds_per_quarter: thirty_seconds,
        })
    }

    pub fn beat_quarters(self) -> f64 {
        32.0 / (f64::from(self.denominator) * f64::from(self.thirty_seconds_per_quarter))
    }

    pub fn bar_quarters(self) -> f64 {
        self.beat_quarters() * f64::from(self.numerator)
    }
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            numerator: 4,
            denominator: 4,
            thirty_seconds_per_quarter: 8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TempoPoint {
    pub tick: u64,
    pub sec: f64,
    pub quarter: f64,
    pub micros_per_quarter: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct MeterPoint {
    pub tick: u64,
    pub sec: f64,
    pub quarter: f64,
    pub bar: u64,
    pub meter: Meter,
}

#[derive(Clone, Debug)]
pub struct TimingMap {
    pub division: Timing,
    pub tempos: Vec<TempoPoint>,
    pub meters: Vec<MeterPoint>,
}

fn smpte_rate(fps: Fps) -> f64 {
    match fps {
        Fps::Fps29 => 30_000.0 / 1_001.0,
        other => f64::from(other.as_int()),
    }
}

fn seconds_per_tick(division: Timing, us: u32) -> f64 {
    match division {
        Timing::Metrical(ppq) => f64::from(us) / (1e6 * f64::from(ppq.as_int())),
        Timing::Timecode(fps, sub) => 1.0 / (smpte_rate(fps) * f64::from(sub)),
    }
}

fn coordinates(division: Timing, at: TempoPoint, tick: u64) -> (f64, f64) {
    let delta = (tick - at.tick) as f64;
    let step = seconds_per_tick(division, at.micros_per_quarter);
    match division {
        Timing::Metrical(ppq) => (at.sec + delta * step, tick as f64 / f64::from(ppq.as_int())),
        Timing::Timecode(_, _) => (
            tick as f64 * step,
            at.quarter + delta * step * 1e6 / f64::from(at.micros_per_quarter),
        ),
    }
}

// Stable file order breaks ties. A real tick-zero event replaces the default.
fn changes<T>(mut events: Vec<(u64, T)>, default: T) -> Vec<(u64, T)> {
    events.sort_by_key(|e| e.0);
    let mut resolved = vec![(0, default)];
    for (tick, value) in events {
        if resolved.last().is_some_and(|last| last.0 == tick) {
            resolved.pop();
        }
        resolved.push((tick, value));
    }
    resolved
}

fn snap_integer(x: f64) -> f64 {
    snap_at_scale(x, x)
}

// Subtracting a bar/beat origin does not recover the precision of the original timestamp.
fn snap_at_scale(x: f64, original_scale: f64) -> f64 {
    let nearest = x.round();
    if (x - nearest).abs() <= (8.0 * f64::EPSILON * original_scale.abs().max(1.0)).min(1e-7) {
        nearest
    } else {
        x
    }
}

impl TimingMap {
    pub fn new(
        division: Timing,
        tempos: Vec<(u64, u32)>,
        meters: Vec<(u64, Meter)>,
    ) -> Result<Self> {
        match division {
            Timing::Metrical(ppq) => ensure!(ppq.as_int() > 0, "MIDI division has zero PPQ"),
            Timing::Timecode(_, sub) => ensure!(sub > 0, "MIDI division has zero SMPTE subframes"),
        }
        let mut map = Self {
            division,
            tempos: Vec::new(),
            meters: Vec::new(),
        };
        let mut last = TempoPoint {
            tick: 0,
            sec: 0.0,
            quarter: 0.0,
            micros_per_quarter: 500_000,
        };
        for (tick, micros_per_quarter) in changes(tempos, 500_000) {
            ensure!(micros_per_quarter > 0, "zero tempo at tick {tick}");
            let (sec, quarter) = coordinates(division, last, tick);
            last = TempoPoint {
                tick,
                sec,
                quarter,
                micros_per_quarter,
            };
            map.tempos.push(last);
        }
        for (tick, meter) in changes(meters, Meter::default()) {
            ensure!(
                meter.numerator != 0
                    && meter.denominator.is_power_of_two()
                    && meter.thirty_seconds_per_quarter != 0,
                "invalid time signature at tick {tick}"
            );
            let quarter = map.tick_to_quarter(tick);
            let mut bar = 1;
            if let Some(previous) = map.meters.last() {
                if previous.meter == meter {
                    continue;
                }
                // A meter change partway through a bar closes that partial bar.
                let bars = (quarter - previous.quarter) / previous.meter.bar_quarters();
                bar = previous.bar.saturating_add(
                    snap_at_scale(bars, quarter / previous.meter.bar_quarters()).ceil() as u64,
                );
            }
            map.meters.push(MeterPoint {
                tick,
                sec: map.tick_to_sec(tick),
                quarter,
                bar,
                meter,
            });
        }
        Ok(map)
    }

    fn tempo_at_tick(&self, tick: u64) -> TempoPoint {
        self.tempos[self.tempos.partition_point(|p| p.tick <= tick) - 1]
    }

    fn tempo_at_sec(&self, sec: f64) -> TempoPoint {
        self.tempos[self.tempos.partition_point(|p| p.sec <= sec.max(0.0)) - 1]
    }

    pub fn tick_to_sec(&self, tick: u64) -> f64 {
        coordinates(self.division, self.tempo_at_tick(tick), tick).0
    }

    pub fn tick_to_quarter(&self, tick: u64) -> f64 {
        coordinates(self.division, self.tempo_at_tick(tick), tick).1
    }

    /// Nearest original file tick. BBT is evaluated continuously, even at low PPQ.
    pub fn sec_to_tick(&self, sec: f64) -> u64 {
        let p = self.tempo_at_sec(sec);
        let delta = (sec.max(0.0) - p.sec) / seconds_per_tick(self.division, p.micros_per_quarter);
        p.tick.saturating_add(delta.round() as u64)
    }

    pub fn sec_to_quarter(&self, sec: f64) -> f64 {
        let p = self.tempo_at_sec(sec);
        p.quarter + (sec.max(0.0) - p.sec) * 1e6 / f64::from(p.micros_per_quarter)
    }

    pub fn quarter_to_sec(&self, quarter: f64) -> f64 {
        let q = quarter.max(0.0);
        let p = self.tempos[self.tempos.partition_point(|p| p.quarter <= q) - 1];
        p.sec + (q - p.quarter) * f64::from(p.micros_per_quarter) / 1e6
    }

    fn meter_point_at_sec(&self, sec: f64) -> MeterPoint {
        self.meters[self.meters.partition_point(|p| p.sec <= sec.max(0.0)) - 1]
    }

    pub fn meter_at_sec(&self, sec: f64) -> Meter {
        self.meter_point_at_sec(sec).meter
    }

    pub fn bar_start_quarter(&self, bar: u64) -> f64 {
        let bar = bar.max(1);
        let p = self.meters[self.meters.partition_point(|p| p.bar <= bar) - 1];
        p.quarter + (bar - p.bar) as f64 * p.meter.bar_quarters()
    }

    /// One-based bar/denominator beat, then zero-based ticks at 480 per MIDI quarter.
    pub fn sec_to_bbt(&self, sec: f64) -> (u64, u8, u32) {
        let q = self.sec_to_quarter(sec);
        let p = self.meter_point_at_sec(sec);
        let beat_len = p.meter.beat_quarters();
        let display_ticks = snap_at_scale((q - p.quarter).max(0.0) * 480.0, q * 480.0);
        let beat_ticks = beat_len * 480.0;
        let elapsed = snap_at_scale(display_ticks / beat_ticks, q / beat_len);
        let beats = elapsed.floor() as u64;
        let n = u64::from(p.meter.numerator);
        let sub = snap_at_scale(
            (display_ticks - beats as f64 * beat_ticks).max(0.0),
            q * 480.0,
        )
        .floor() as u32;
        (p.bar.saturating_add(beats / n), (beats % n) as u8 + 1, sub)
    }
}

/// Zero-based frame indices; the end of the song is exclusive.
#[derive(Clone, Copy, Debug)]
pub struct FrameClock(NonZeroU32);

impl FrameClock {
    pub fn new(fps: u32) -> Result<Self> {
        Ok(Self(
            NonZeroU32::new(fps).ok_or_else(|| anyhow::anyhow!("fps must be positive"))?,
        ))
    }
    pub fn frame_time(self, frame: u64) -> f64 {
        frame as f64 / f64::from(self.0.get())
    }
    pub fn frame_at(self, sec: f64) -> u64 {
        snap_integer(sec.max(0.0) * f64::from(self.0.get())).floor() as u64
    }
    pub fn frame_count(self, duration: f64) -> u64 {
        snap_integer(duration.max(0.0) * f64::from(self.0.get())).ceil() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }
    fn ppq(n: u16) -> Timing {
        Timing::Metrical(n.into())
    }

    #[test]
    fn tempo_segments_round_trip_at_and_around_changes() {
        let m = TimingMap::new(
            ppq(480),
            vec![(1440, 333_333), (480, 900_000), (480, 750_000)],
            vec![],
        )
        .unwrap();
        close(m.tick_to_sec(480), 0.5);
        close(m.tick_to_sec(1440), 2.0);
        close(m.tick_to_sec(1920), 2.333333);
        for tick in (0..3600).chain([10_000_000]) {
            let t = m.tick_to_sec(tick);
            assert_eq!(m.sec_to_tick(t), tick);
            close(m.sec_to_quarter(t), tick as f64 / 480.0);
            close(m.quarter_to_sec(m.tick_to_quarter(tick)), t);
        }
        assert_eq!(m.sec_to_tick(-3.0), 0);
    }

    #[test]
    fn denominator_beats_normalize_to_480_per_quarter() {
        let m = TimingMap::new(
            ppq(96),
            vec![],
            vec![
                (384, Meter::from_smf(6, 3, 8).unwrap()),
                (672, Meter::from_smf(2, 1, 8).unwrap()),
            ],
        )
        .unwrap();
        assert_eq!(m.sec_to_bbt(0.25), (1, 1, 240));
        assert_eq!(m.sec_to_bbt(2.0), (2, 1, 0));
        assert_eq!(m.sec_to_bbt(2.125), (2, 1, 120));
        assert_eq!(m.sec_to_bbt(2.25), (2, 2, 0));
        assert_eq!(m.sec_to_bbt(3.5), (3, 1, 0));
        assert_eq!(m.sec_to_bbt(4.25), (3, 1, 720));
        assert_eq!(m.sec_to_bbt(4.5), (3, 2, 0));
        // Low-PPQ files still have a continuous HUD.
        assert_eq!(m.sec_to_bbt(1.0 / 960.0), (1, 1, 1));
        close(m.bar_start_quarter(3), 7.0);
    }

    #[test]
    fn partial_bars_redundant_signatures_and_tied_events() {
        let three = Meter::from_smf(3, 2, 8).unwrap();
        let m = TimingMap::new(
            ppq(480),
            vec![(0, 600_000)],
            vec![
                (480, Meter::default()),
                (720, Meter::from_smf(7, 3, 8).unwrap()),
                (720, three),
                (960, three),
                (2160, Meter::from_smf(7, 3, 8).unwrap()),
            ],
        )
        .unwrap();
        assert_eq!(m.meters.len(), 3);
        assert_eq!(m.sec_to_bbt(m.tick_to_sec(719)).0, 1);
        assert_eq!(m.sec_to_bbt(m.tick_to_sec(720)), (2, 1, 0));
        assert_eq!(m.sec_to_bbt(m.tick_to_sec(2160)), (3, 1, 0));
        close(m.bar_start_quarter(2), 1.5);
        close(m.bar_start_quarter(4), 8.0);
    }

    #[test]
    fn smpte_ticks_have_fixed_seconds_and_tempo_drives_musical_position() {
        let m = TimingMap::new(
            Timing::Timecode(Fps::Fps25, 40),
            vec![(1000, 1_000_000)],
            vec![],
        )
        .unwrap();
        close(m.tick_to_sec(2500), 2.5);
        close(m.tick_to_quarter(2500), 3.5);
        assert_eq!(m.sec_to_bbt(3.0), (2, 1, 0));
        assert_eq!(m.sec_to_tick(2.5), 2500);
        let drop = TimingMap::new(Timing::Timecode(Fps::Fps29, 80), vec![], vec![]).unwrap();
        close(drop.tick_to_sec(2_400_000), 1001.0);
        assert_eq!(drop.sec_to_tick(1001.0), 2_400_000);
    }

    #[test]
    fn nonstandard_notation_and_invalid_divisions() {
        let m = TimingMap::new(
            ppq(48),
            vec![],
            vec![(0, Meter::from_smf(4, 2, 16).unwrap())],
        )
        .unwrap();
        assert_eq!(m.sec_to_bbt(0.25), (1, 2, 0));
        assert!(TimingMap::new(ppq(0), vec![], vec![]).is_err());
        assert!(TimingMap::new(Timing::Timecode(Fps::Fps30, 0), vec![], vec![]).is_err());
        assert!(TimingMap::new(ppq(48), vec![(50, 0)], vec![]).is_err());
        assert!(Meter::from_smf(0, 2, 8).is_err());
        assert!(Meter::from_smf(4, 48, 8).is_err());
    }

    #[test]
    fn absolute_frame_index_is_stable_over_long_exports() {
        let clock = FrameClock::new(60).unwrap();
        for i in [0, 1, 59, 60, 1800, 9_999_999] {
            assert_eq!(clock.frame_at(clock.frame_time(i)), i);
        }
        close(clock.frame_time(1800), 30.0);
        assert_eq!(clock.frame_at(1.0 - 1e-8), 59);
        assert_eq!(clock.frame_count(0.0), 0);
        assert_eq!(clock.frame_count(1.0), 60);
        assert_eq!(clock.frame_count(1.00001), 61);
        assert!(FrameClock::new(0).is_err());
    }

    #[test]
    fn bbt_does_not_lose_one_display_tick_after_long_or_fractional_tempo_segments() {
        let map = TimingMap::new(
            ppq(480),
            vec![(0, 456_789), (8123, 375_001), (80_003, 777_777)],
            vec![(96_000, Meter::from_smf(7, 3, 8).unwrap())],
        )
        .unwrap();
        for tick in (0..120_000).chain(1_000_000..1_000_500) {
            let expected = if tick < 96_000 {
                (
                    1 + tick / 1920,
                    (1 + tick / 480 % 4) as u8,
                    (tick % 480) as u32,
                )
            } else {
                let delta = tick - 96_000;
                (
                    51 + delta / 1680,
                    (1 + delta / 240 % 7) as u8,
                    (delta % 240) as u32,
                )
            };
            assert_eq!(
                map.sec_to_bbt(map.tick_to_sec(tick)),
                expected,
                "source tick {tick}"
            );
        }
    }
}
