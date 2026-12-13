#![cfg(feature = "renderer")]
use midi_unfolder::render::video_decoder::{FrameReader, VideoSource};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Clip(PathBuf);
impl Drop for Clip {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn ffmpeg_frames_at_seeks_and_across_loops_match_sequential_rgba() {
    if !Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        eprintln!("system FFmpeg unavailable");
        return;
    }
    let clip = Clip(std::env::temp_dir().join(format!(
            "midi-unfolder-clip-{}-{}.mkv",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    let mut process = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            "32x16",
            "-r",
            "8",
            "-i",
            "pipe:0",
            "-c:v",
            "ffv1",
            "-threads",
            "1",
        ])
        .arg(&clip.0)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    for n in 0..17u8 {
        input
            .write_all(&[n * 14, n * 9, 240 - n * 5].repeat(32 * 16))
            .unwrap();
    }
    drop(input);
    assert!(process.wait().unwrap().success());
    let (source, poster) = VideoSource::open(&clip.0, 64, 64, 8).unwrap();
    assert_eq!((source.width, source.height), (64, 32));
    assert_eq!(poster.len(), 64 * 32 * 4);
    assert_eq!(source.frame_at(0., 1., -0.2), 0);
    assert_eq!(source.frame_at(1., 2., -0.25), 14);
    let mut stream = FrameReader::open(&source, 0, false).unwrap();
    let mut frames = vec![];
    while let Some(frame) = stream.next_rgba().unwrap() {
        frames.push(frame);
    }
    assert_eq!(frames.len(), 17);
    for i in 1..17 {
        assert_ne!(frames[i], frames[i - 1]);
    }
    for i in [0, 1, 9, 16, 18, 35, 173] {
        let mut jumped = FrameReader::open(&source, i, true).unwrap();
        for j in 0..3 {
            assert_eq!(
                &jumped.next_rgba().unwrap().unwrap()[..4],
                &frames[((i + j) % 17) as usize][..4],
                "seek {i}, step {j}"
            );
        }
    }
    let mut beyond = FrameReader::open(&source, 100, false).unwrap();
    assert_eq!(beyond.next_rgba().unwrap().unwrap(), frames[16]);
    assert!(beyond.next_rgba().unwrap().is_none());

    // At 12 Hz this clip has 25.5 output frames per cycle. A decoder that
    // resets the sample grid to zero every loop loses a frame at indices 27, 30, ...
    let (resampled, _) = VideoSource::open(&clip.0, 64, 64, 12).unwrap();
    for first in [0, 19, 26, 147, 1013] {
        let mut stream = FrameReader::open(&resampled, first, true).unwrap();
        for i in first..first + 34 {
            let native = (i * 2 / 3 % 17) as usize;
            assert_eq!(
                &stream.next_rgba().unwrap().unwrap()[..4],
                &frames[native][..4],
                "12 Hz output {i} after seek to {first}, native frame {native}"
            );
        }
    }
}
