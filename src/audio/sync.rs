use anyhow::{Context, Result, ensure};
use rodio::{
    Decoder, OutputStream, Sink, Source,
    source::{SeekError, UniformSourceIterator},
};
use std::{
    fs::File,
    io::BufReader,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

// Uniform, interleaved PCM permits exact seeks even with variable-bitrate inputs.
// Silence after a short audio file keeps the same device clock driving the MIDI tail.
struct Pcm {
    samples: Vec<i16>,
    cursor: usize,
    channels: u16,
    rate: u32,
}

impl Iterator for Pcm {
    type Item = i16;
    fn next(&mut self) -> Option<i16> {
        let sample = self.samples.get(self.cursor).copied().unwrap_or(0);
        self.cursor = self.cursor.saturating_add(1);
        Some(sample)
    }
}

impl Source for Pcm {
    fn channels(&self) -> u16 {
        self.channels
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let frame = (pos.as_secs_f64() * f64::from(self.rate)).round() as usize;
        self.cursor = frame.saturating_mul(usize::from(self.channels));
        Ok(())
    }
}

struct Device {
    sink: Sink,
    _stream: OutputStream,
}
impl Device {
    fn open(pcm: Pcm) -> Result<Self> {
        let (stream, handle) =
            OutputStream::try_default().context("open default audio output device")?;
        let sink = Sink::try_new(&handle).context("create audio sink")?;
        sink.pause();
        sink.append(pcm);
        Ok(Self {
            sink,
            _stream: stream,
        })
    }
}
enum Clock {
    Device(Device),
    Monotonic { base: f64, anchor: Instant },
}

pub struct Transport {
    clock: Clock,
    pub duration: f64,
    pub playing: bool,
    pub seek_serial: u64,
}

pub fn probe_audio_duration(path: &Path) -> Option<f64> {
    if path.as_os_str().is_empty() || !path.is_file() {
        return None;
    }
    let mut cmd = Command::new("ffprobe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=noprint_wrappers=1:nokey=1",
    ]);
    cmd.arg(path);
    if let Ok(output) = cmd.output()
        && output.status.success()
        && let Ok(s) = std::str::from_utf8(&output.stdout)
        && let Ok(dur) = s.trim().parse::<f64>()
        && dur > 0.0
        && dur.is_finite()
    {
        return Some(dur);
    }
    if let Ok(file) = File::open(path)
        && let Ok(decoder) = Decoder::new(BufReader::new(file))
    {
        if let Some(dur) = decoder.total_duration() {
            return Some(dur.as_secs_f64());
        }
        let channels = decoder.channels();
        let rate = decoder.sample_rate();
        if channels > 0 && rate > 0 {
            let count = UniformSourceIterator::<_, i16>::new(decoder, channels, rate).count();
            let dur = count as f64 / (f64::from(channels) * f64::from(rate));
            if dur > 0.0 && dur.is_finite() {
                return Some(dur);
            }
        }
    }
    None
}

impl Transport {
    pub fn open(path: &Path, duration: f64) -> Result<Self> {
        let mut final_duration = duration;
        let clock = if path.as_os_str().is_empty() {
            Clock::Monotonic {
                base: 0.0,
                anchor: Instant::now(),
            }
        } else {
            let file =
                File::open(path).with_context(|| format!("open audio {}", path.display()))?;
            let decoder = Decoder::new(BufReader::new(file))
                .with_context(|| format!("decode audio {}", path.display()))?;
            let channels = decoder.channels();
            let rate = decoder.sample_rate();
            ensure!(
                channels > 0 && rate > 0,
                "invalid audio channel count or sample rate"
            );
            let expected =
                ((duration * f64::from(rate)).ceil() as usize).saturating_mul(channels as usize);
            let mut samples = Vec::with_capacity(expected);
            for sample in UniformSourceIterator::<_, i16>::new(decoder, channels, rate) {
                samples.push(sample);
            }
            let audio_dur = samples.len() as f64 / (f64::from(channels) * f64::from(rate));
            if audio_dur > 0.0 && audio_dur.is_finite() {
                final_duration = audio_dur;
            }
            Clock::Device(Device::open(Pcm {
                samples,
                cursor: 0,
                channels,
                rate,
            })?)
        };
        Ok(Self {
            clock,
            duration: final_duration,
            playing: false,
            seek_serial: 0,
        })
    }

    pub fn position(&self) -> f64 {
        let sec = match &self.clock {
            Clock::Device(device) => device.sink.get_pos().as_secs_f64(),
            Clock::Monotonic { base, anchor } => {
                base + if self.playing {
                    anchor.elapsed().as_secs_f64()
                } else {
                    0.0
                }
            }
        };
        sec.min(self.duration)
    }

    pub fn set_playing(&mut self, play: bool) {
        if self.playing == play {
            return;
        }
        let sec = self.position();
        match &mut self.clock {
            Clock::Device(device) => {
                if play {
                    device.sink.play()
                } else {
                    device.sink.pause()
                }
            }
            Clock::Monotonic { base, anchor } => {
                *base = sec;
                *anchor = Instant::now();
            }
        }
        self.playing = play;
    }

    pub fn seek(&mut self, sec: f64) -> Result<()> {
        let sec = sec.clamp(0.0, self.duration);
        match &mut self.clock {
            Clock::Device(device) => device
                .sink
                .try_seek(Duration::from_secs_f64(sec))
                .map_err(|e| anyhow::anyhow!("seek audio output: {e}"))?,
            Clock::Monotonic { base, anchor } => {
                *base = sec;
                *anchor = Instant::now();
            }
        }
        self.seek_serial = self.seek_serial.wrapping_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeking_is_sample_aligned_and_a_short_audio_tail_is_silent() {
        let mut pcm = Pcm {
            samples: vec![1, 2, 3, 4],
            cursor: 0,
            channels: 2,
            rate: 1000,
        };
        pcm.try_seek(Duration::from_millis(1)).unwrap();
        assert_eq!(pcm.by_ref().take(4).collect::<Vec<_>>(), [3, 4, 0, 0]);
        pcm.try_seek(Duration::ZERO).unwrap();
        assert_eq!(pcm.next(), Some(1));
    }
    #[test]
    fn paused_transport_clamps_seeks_and_does_not_move() {
        let mut t = Transport::open(Path::new(""), 8.0).unwrap();
        t.seek(12.0).unwrap();
        assert_eq!(t.position(), 8.0);
        t.seek(-1.0).unwrap();
        assert_eq!(t.position(), 0.0);
        t.set_playing(true);
        t.set_playing(false);
        let pos = t.position();
        assert_eq!(t.position(), pos);
        assert_eq!(t.seek_serial, 2);
    }
}
