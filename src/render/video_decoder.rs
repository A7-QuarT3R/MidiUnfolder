//! A single FFmpeg raw-RGBA reader serves both fixed-step and device-clock consumers.
use anyhow::{Context, Result, bail, ensure};
use crossbeam_channel::{Receiver, TryRecvError, bounded};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

#[derive(Clone, Debug)]
pub struct VideoSource {
    path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    duration: Option<f64>,
}

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // Avoid a console window per decoder when launched from an IDE.
    }
    cmd.args(["-nostdin", "-hide_banner"]);
    cmd
}

fn duration_from_log(log: &str) -> Option<f64> {
    let stamp = log.split("Duration: ").nth(1)?.split(',').next()?.trim();
    let mut parts = stamp.split(':');
    let sec = parts.next()?.parse::<u32>().ok()? as f64 * 3600.0
        + parts.next()?.parse::<u32>().ok()? as f64 * 60.0
        + parts.next()?.parse::<f64>().ok()?;
    (sec > 0.0 && sec.is_finite()).then_some(sec)
}

fn video_duration(path: &Path, tail: bool) -> Option<f64> {
    // Packet timestamps keep their native time base. The human-readable container
    // duration is rounded to centiseconds and may include a longer audio track.
    let mut cmd = ffmpeg();
    cmd.args(["-loglevel", "error", "-copyts", "-start_at_zero"]);
    if tail {
        cmd.args(["-sseof", "-2"]);
    }
    let out = cmd
        .arg("-i")
        .arg(path)
        .args(["-map", "0:v:0", "-c:v", "copy", "-f", "framecrc", "pipe:1"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let data = std::str::from_utf8(&out.stdout).ok()?;
    let time_base = data.lines().find_map(|s| s.strip_prefix("#tb 0: "))?;
    let (num, den) = time_base.split_once('/')?;
    let scale = num.parse::<f64>().ok()? / den.parse::<f64>().ok()?;
    let end = data
        .lines()
        .filter(|s| !s.starts_with('#'))
        .filter_map(|s| {
            let mut cols = s.split(',').skip(2);
            let pts = cols.next()?.trim().parse::<i64>().ok()?;
            let dur = cols.next()?.trim().parse::<i64>().ok()?;
            (dur > 0).then_some(pts + dur)
        })
        .max()? as f64
        * scale;
    (end > 0. && end.is_finite()).then_some(end)
}

impl VideoSource {
    pub fn open(path: &Path, width: u32, height: u32, fps: u32) -> Result<(Self, Vec<u8>)> {
        ensure!(
            width > 0 && height > 0 && fps > 0 && fps <= i32::MAX as u32,
            "invalid video dimensions or fps"
        );
        ensure!(
            ffmpeg()
                .arg("-version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .context("video background requires ffmpeg on PATH")?
                .success(),
            "ffmpeg -version failed"
        );
        // PAM supplies the dimensions of the autorotated, square-pixel picture and a poster
        // in one call. No ffprobe binary or assumptions about the original container are needed.
        let scale = format!(
            "scale=w='max(1,round(min({width},{height}*dar)))':h='max(1,round(min({height},{width}/dar)))',setsar=1"
        );
        let out = ffmpeg()
            .args(["-loglevel", "info", "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-vf",
                &scale,
                "-frames:v",
                "1",
                "-threads:v",
                "1",
                "-c:v",
                "pam",
                "-pix_fmt",
                "rgba",
                "-f",
                "image2pipe",
                "pipe:1",
            ])
            .output()
            .with_context(|| format!("open video {}", path.display()))?;
        let log = String::from_utf8_lossy(&out.stderr);
        ensure!(
            out.status.success(),
            "FFmpeg could not decode {}: {}",
            path.display(),
            log.trim()
        );
        let mark = b"ENDHDR\n";
        let boundary = out
            .stdout
            .windows(mark.len())
            .position(|w| w == mark)
            .context("missing FFmpeg PAM header")?
            + mark.len();
        let header = std::str::from_utf8(&out.stdout[..boundary])?;
        let dimension = |key: &str| -> Result<u32> {
            Ok(header
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .context("invalid FFmpeg image dimensions")?
                .parse()?)
        };
        let (width, height) = (dimension("WIDTH ")?, dimension("HEIGHT ")?);
        let data = out.stdout[boundary..].to_vec();
        ensure!(
            data.len() as u64 == u64::from(width) * u64::from(height) * 4,
            "invalid poster frame size"
        );
        let duration = video_duration(path, true)
            .or_else(|| video_duration(path, false))
            .or_else(|| duration_from_log(&log));
        Ok((
            Self {
                path: path.to_owned(),
                width,
                height,
                fps,
                duration,
            },
            data,
        ))
    }

    pub fn frame_at(&self, song_sec: f64, rate: f64, offset: f64) -> u64 {
        ((song_sec.mul_add(rate, offset).max(0.0) * f64::from(self.fps)) + 1e-9).floor() as u64
    }
}

#[derive(Default)]
struct ProcessState {
    cancelled: bool,
    child: Option<Child>,
}
#[derive(Default)]
struct Process(Mutex<ProcessState>);
impl Process {
    fn launch(&self, mut cmd: Command) -> Result<ChildStdout> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("decoder process lock failed"))?;
        ensure!(!state.cancelled, "decoder stopped");
        if let Some(mut old) = state.child.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        let mut child = cmd
            .stdout(Stdio::piped())
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .context("start FFmpeg RGBA decoder")?;
        let stdout = child.stdout.take().context("open FFmpeg pipe")?;
        state.child = Some(child);
        Ok(stdout)
    }
    fn cancel(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.cancelled = true;
            if let Some(c) = s.child.as_mut() {
                let _ = c.kill();
            }
        }
    }
    fn finish(&self) -> Result<()> {
        if let Some(mut c) = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("decoder process lock failed"))?
            .child
            .take()
        {
            let status = c.wait()?;
            ensure!(
                status.success(),
                "FFmpeg video decoder exited with {status}"
            );
        }
        Ok(())
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if let Ok(state) = self.0.get_mut()
            && let Some(c) = state.child.as_mut()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub struct FrameReader {
    control: Arc<Process>,
    source: VideoSource,
    output: Option<ChildStdout>,
    looping: bool,
    index: u64,
    cycle: Option<u64>,
    next_local: u64,
    last: Option<Arc<Vec<u8>>>,
}

impl FrameReader {
    pub fn open(source: &VideoSource, index: u64, looping: bool) -> Result<Self> {
        let mut reader = Self {
            control: Arc::default(),
            source: source.clone(),
            output: None,
            looping,
            index,
            cycle: None,
            next_local: 0,
            last: None,
        };
        if !looping && let Some(frames) = reader.period() {
            reader.index = reader.index.min(frames.ceil() as u64 - 1);
        }
        let (cycle, local) = reader.location().context("video has no frames")?;
        reader.start_cycle(cycle, local)?;
        Ok(reader)
    }
    fn period(&self) -> Option<f64> {
        self.source.duration.map(|d| {
            let n = d * f64::from(self.source.fps);
            if (n - n.round()).abs() < 1e-8 {
                n.round().max(1.)
            } else {
                n
            }
        })
    }
    fn location(&self) -> Option<(u64, u64)> {
        let Some(period) = self.period() else {
            return Some((0, self.index));
        };
        if !self.looping {
            return (self.index < period.ceil() as u64).then_some((0, self.index));
        }
        let cycle = ((self.index as f64 / period) + 1e-12).floor() as u64;
        let local = ((self.index as f64 - cycle as f64 * period) + 1e-8)
            .max(0.)
            .floor() as u64;
        Some((cycle, local.min(period.ceil() as u64 - 1)))
    }
    fn start_cycle(&mut self, cycle: u64, local: u64) -> Result<()> {
        let source = &self.source;
        let seek_frame = local.saturating_sub(u64::from(source.fps));
        let mut cmd = ffmpeg();
        cmd.args(["-loglevel", "error", "-copyts", "-start_at_zero"]);
        if self.looping && source.duration.is_none() {
            cmd.args(["-stream_loop", "-1"]);
        }
        if seek_frame != 0 {
            cmd.args([
                "-noaccurate_seek",
                "-ss",
                &format!("{:.12}", seek_frame as f64 / f64::from(source.fps)),
            ]);
        }
        let skip = local - seek_frame;
        // If the clip lasts a fractional number of output frames, the loop starts
        // between samples. Shift the next resampling grid by that fraction.
        let start = cycle as f64 * self.period().unwrap_or(0.);
        let first = (start - 1e-8).ceil();
        let subdivisions = (i32::MAX as u64 / u64::from(source.fps)).min(1_000_000);
        let shift = (seek_frame as f64 + (first - start).max(0.)) * subdivisions as f64;
        let time_base = u64::from(source.fps) * subdivisions;
        let filter = format!(
            "settb=1/{time_base},setpts=PTS-{shift:.0},fps={}:start_time=0:round=up:eof_action=pass,trim=start_frame={skip},scale={}:{},setsar=1",
            source.fps, source.width, source.height
        );
        cmd.arg("-i").arg(&source.path).args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-filter_threads",
            "1",
            "-vf",
            &filter,
            "-threads:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ]);
        self.output = Some(self.control.launch(cmd)?);
        self.cycle = Some(cycle);
        self.next_local = local;
        self.last = None;
        Ok(())
    }

    /// Return one RGBA frame, blocking until it is complete. EOF only occurs between frames.
    pub fn next_rgba(&mut self) -> Result<Option<Arc<Vec<u8>>>> {
        let Some((cycle, local)) = self.location() else {
            return Ok(None);
        };
        if self.cycle != Some(cycle) {
            self.start_cycle(cycle, local)?;
        }
        while self.next_local <= local && self.output.is_some() {
            let mut data = vec![0; self.source.width as usize * self.source.height as usize * 4];
            let mut filled = 0;
            while filled < data.len() {
                match self.output.as_mut().unwrap().read(&mut data[filled..]) {
                    Ok(0) if filled == 0 => {
                        self.control.finish()?;
                        self.output = None;
                        break;
                    }
                    Ok(0) => bail!("truncated FFmpeg RGBA frame"),
                    Ok(n) => filled += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e).context("read FFmpeg frame"),
                }
            }
            if filled == data.len() {
                self.last = Some(Arc::new(data));
                self.next_local += 1;
            }
        }
        self.index += 1;
        if self.output.is_none() && self.source.duration.is_none() {
            return Ok(None);
        }
        Ok(self.last.clone())
    }
}

impl Drop for FrameReader {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

type Frame = (u64, Arc<Vec<u8>>);
struct Worker {
    receiver: Option<Receiver<Result<Frame>>>,
    child: Arc<Process>,
    thread: Option<JoinHandle<()>>,
}
impl Worker {
    fn start(source: &VideoSource, first: u64, looping: bool) -> Result<Self> {
        let mut reader = FrameReader::open(source, first, looping)?;
        let child = reader.control.clone();
        let (sender, receiver) = bounded(6);
        let thread = thread::Builder::new()
            .name("midi-unfolder-video".into())
            .spawn(move || {
                for index in first.. {
                    match reader.next_rgba() {
                        Ok(Some(bytes)) => {
                            if sender.send(Ok((index, bytes))).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(err) => {
                            let _ = sender.send(Err(err));
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            receiver: Some(receiver),
            child,
            thread: Some(thread),
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.receiver.take(); // Unblocks send when all six slots are full.
        self.child.cancel(); // Unblocks a pending pipe read, including after a loop boundary.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct VideoPlayer {
    pub source: VideoSource,
    looping: bool,
    worker: Worker,
    pending: Option<Frame>,
    last_target: u64,
    seek_serial: u64,
}
impl VideoPlayer {
    pub fn new(source: VideoSource, looping: bool, first: u64) -> Result<Self> {
        let worker = Worker::start(&source, first, looping)?;
        Ok(Self {
            source,
            looping,
            worker,
            pending: None,
            last_target: first,
            seek_serial: 0,
        })
    }

    /// Nonblocking display sampling. A paused frame is still allowed to arrive after a seek.
    pub fn poll(&mut self, target: u64, seek_serial: u64) -> Result<Option<Arc<Vec<u8>>>> {
        if self.seek_serial != seek_serial
            || target < self.last_target
            || target.saturating_sub(self.last_target) > u64::from(self.source.fps) * 2
        {
            self.restart_at(target)?;
            self.seek_serial = seek_serial;
        }
        self.last_target = target;
        let mut selected = None;
        loop {
            let frame = if let Some(frame) = self.pending.take() {
                frame
            } else {
                match self.worker.receiver.as_ref().unwrap().try_recv() {
                    Ok(frame) => frame?,
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                }
            };
            if frame.0 > target {
                self.pending = Some(frame);
                break;
            }
            selected = Some(frame);
        }
        // At high playback rates a slow decoder can fall behind even though the
        // clock advances by only one display frame at a time.
        if let Some((index, _)) = &selected
            && target.saturating_sub(*index) > u64::from(self.source.fps).max(6)
        {
            self.restart_at(target)?;
        }
        Ok(selected.map(|(_, pixels)| pixels))
    }

    fn restart_at(&mut self, frame: u64) -> Result<()> {
        self.worker = Worker::start(&self.source, frame, self.looping)?;
        self.pending = None;
        Ok(())
    }
}
