use super::{
    Playhead, PreparedScene, Ready, Scene, background, draw, hud, piano_roll, spawn_camera,
    wait_for_gpu,
};
use crate::{config::Config, core::midi::MidiSong};
use anyhow::{Context, Result, ensure};
use bevy::{
    app::ScheduleRunnerPlugin,
    asset::RenderAssetUsages,
    prelude::*,
    render::{
        Render, RenderApp, RenderSet,
        camera::RenderTarget,
        extract_resource::ExtractResourcePlugin,
        render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages},
        view::screenshot::{Screenshot, ScreenshotCaptured, trigger_screenshots},
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use indicatif::{ProgressBar, ProgressStyle};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::atomic::Ordering,
    thread::JoinHandle,
    time::Duration,
};

#[derive(Resource)]
struct Exporter {
    width: u32,
    height: u32,
    fps: u32,
    total_frames: u64,
    current_frame: u64,
    dump_frame: Option<u64>,
    output_path: PathBuf,
    target: Handle<Image>,
    ffmpeg_stdin: Option<ChildStdin>,
    ffmpeg_child: Option<Child>,
    ffmpeg_stderr: Option<JoinHandle<String>>,
    progress_bar: Option<ProgressBar>,
    started: bool,
}

fn advance_playhead(song: &MidiSong, head: &mut Playhead, frame: u64, fps: u32) {
    let sec = frame as f64 / fps as f64;
    let (bar, beat, sub) = song.timing.sec_to_bbt(sec);
    head.sec = sec;
    head.quarter = song.timing.sec_to_quarter(sec);
    head.bar = bar;
    head.beat = beat;
    head.sub = sub;
    head.seek_serial += 1;
}

fn finish_ffmpeg_on_write_error(
    exporter: &mut Exporter,
    write_err: std::io::Error,
    exit: &mut EventWriter<AppExit>,
) {
    exporter.ffmpeg_stdin.take();
    if let Some(mut child) = exporter.ffmpeg_child.take() {
        let status = child.wait();
        let stderr_text = exporter
            .ffmpeg_stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if let Ok(s) = status
            && s.success()
        {
            if let Some(pb) = exporter.progress_bar.as_ref() {
                pb.finish_with_message("Export complete");
            }
            println!("Exported video to {}", exporter.output_path.display());
            exit.write(AppExit::Success);
            return;
        }
        if !stderr_text.is_empty() {
            eprintln!("MidiUnfolder: ffmpeg stderr:\n{stderr_text}");
        }
    }
    if let Some(pb) = exporter.progress_bar.as_ref() {
        pb.abandon_with_message("写入 FFmpeg 管道失败");
    }
    eprintln!("MidiUnfolder: failed writing frame to ffmpeg: {write_err}");
    exit.write(AppExit::error());
}

fn finalize_ffmpeg(exporter: &mut Exporter, exit: &mut EventWriter<AppExit>) {
    exporter.ffmpeg_stdin.take();
    if let Some(pb) = exporter.progress_bar.as_ref() {
        pb.set_style(
            ProgressStyle::default_spinner()
                .template("{spinner:.yellow} [{elapsed_precise}] {msg}")
                .unwrap(),
        );
        pb.enable_steady_tick(Duration::from_millis(100));
        pb.set_message("画面渲染完成 (100%)，正在完成 FFmpeg 编码与 MP4 封装，请稍候...");
    }

    let Some(mut child) = exporter.ffmpeg_child.take() else {
        exit.write(AppExit::Success);
        return;
    };
    let status = child.wait();
    let stderr_text = exporter
        .ffmpeg_stderr
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    match status {
        Ok(s) if s.success() => {
            if let Some(pb) = exporter.progress_bar.as_ref() {
                pb.finish_with_message("导出完成！");
            }
            println!("Exported video to {}", exporter.output_path.display());
            exit.write(AppExit::Success);
        }
        Ok(s) => {
            if let Some(pb) = exporter.progress_bar.as_ref() {
                pb.abandon_with_message("FFmpeg 编码失败");
            }
            if !stderr_text.is_empty() {
                eprintln!("MidiUnfolder: ffmpeg stderr:\n{stderr_text}");
            }
            eprintln!("MidiUnfolder: FFmpeg exited with error status: {s}");
            exit.write(AppExit::error());
        }
        Err(e) => {
            if let Some(pb) = exporter.progress_bar.as_ref() {
                pb.abandon_with_message("等待 FFmpeg 进程失败");
            }
            eprintln!("MidiUnfolder: FFmpeg wait failed: {e}");
            exit.write(AppExit::error());
        }
    }
}

fn on_frame_captured(
    trigger: Trigger<ScreenshotCaptured>,
    mut exporter: ResMut<Exporter>,
    song: Res<MidiSong>,
    mut head: ResMut<Playhead>,
    mut commands: Commands,
    mut exit: EventWriter<AppExit>,
) {
    let img = &trigger.event().0;
    let (w, h) = (img.width(), img.height());
    if w != exporter.width || h != exporter.height {
        if let Some(pb) = exporter.progress_bar.as_ref() {
            pb.abandon_with_message("离屏帧尺寸异常");
        }
        eprintln!(
            "MidiUnfolder: captured frame dimensions ({w}x{h}) do not match export resolution ({}x{})",
            exporter.width, exporter.height
        );
        exit.write(AppExit::error());
        return;
    }

    if let Some(target) = exporter.dump_frame {
        let output = &exporter.output_path;
        let dyn_img = match img.clone().try_into_dynamic() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("MidiUnfolder: failed to convert screenshot to image: {e}");
                exit.write(AppExit::error());
                return;
            }
        };
        if let Err(e) = dyn_img.to_rgb8().save(output) {
            eprintln!("MidiUnfolder: failed to save frame {target} to {}: {e}", output.display());
            exit.write(AppExit::error());
        } else {
            println!("Dumped frame {target} to {}", output.display());
            exit.write(AppExit::Success);
        }
        return;
    }

    let expected_bytes = (exporter.width as usize) * (exporter.height as usize) * 4;
    let owned_rgba;
    let raw_bytes: &[u8] = if matches!(
        img.texture_descriptor.format,
        TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm
    ) && img.data.as_ref().is_some_and(|d| d.len() == expected_bytes)
    {
        img.data.as_deref().unwrap()
    } else {
        let dyn_img = match img.clone().try_into_dynamic() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("MidiUnfolder: failed to convert screenshot to image: {e}");
                exit.write(AppExit::error());
                return;
            }
        };
        owned_rgba = dyn_img.into_rgba8();
        owned_rgba.as_raw()
    };

    if let Some(stdin) = exporter.ffmpeg_stdin.as_mut()
        && let Err(e) = stdin.write_all(raw_bytes)
    {
        finish_ffmpeg_on_write_error(&mut exporter, e, &mut exit);
        return;
    }
    if let Some(pb) = exporter.progress_bar.as_ref() {
        pb.inc(1);
    }

    exporter.current_frame += 1;
    if exporter.current_frame >= exporter.total_frames {
        finalize_ffmpeg(&mut exporter, &mut exit);
        return;
    }

    advance_playhead(&song, &mut head, exporter.current_frame, exporter.fps);
    commands.spawn(Screenshot::image(exporter.target.clone()));
}

fn update_export(
    ready: Res<Ready>,
    mut exporter: ResMut<Exporter>,
    song: Res<MidiSong>,
    mut head: ResMut<Playhead>,
    mut commands: Commands,
) {
    if !ready.0.load(Ordering::Acquire) || exporter.started {
        return;
    }
    exporter.started = true;
    let target = exporter.dump_frame.unwrap_or(0);
    exporter.current_frame = target;
    advance_playhead(&song, &mut head, target, exporter.fps);
    commands.spawn(Screenshot::image(exporter.target.clone()));
}

fn setup_export_camera(
    mut commands: Commands,
    scene: Res<Scene>,
    exporter: Res<Exporter>,
) {
    spawn_camera(
        &mut commands,
        &scene,
        RenderTarget::Image(exporter.target.clone().into()),
    );
}

pub fn export(cfg: Config) -> Result<()> {
    ensure!(
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("export requires ffmpeg on PATH")?
            .success(),
        "ffmpeg -version failed"
    );

    let prepared = PreparedScene::load(cfg)?;
    let cfg = &prepared.scene.cfg;
    let width = cfg.general.width;
    let height = cfg.general.height;
    let dump_frame = cfg.export.dump_frame;
    let output_path = cfg.export.output.clone();

    let fps = cfg.general.fps.max(1);
    let mut duration = prepared.song.duration_sec;
    if let Some(audio_dur) = crate::audio::sync::probe_audio_duration(&cfg.general.audio) {
        duration = audio_dur;
    }
    let total_frames = (duration * fps as f64).ceil() as u64;

    let (ffmpeg_stdin, ffmpeg_child, ffmpeg_stderr, progress_bar) = if dump_frame.is_none() {
        let mut cmd = Command::new("ffmpeg");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.args([
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{width}x{height}"),
            "-r",
            &format!("{fps}"),
            "-i",
            "pipe:0",
        ]);
        if !cfg.general.audio.as_os_str().is_empty() && cfg.general.audio.is_file() {
            cmd.arg("-i").arg(&cfg.general.audio);
            cmd.args(["-c:a", "aac", "-b:a", "192k", "-shortest"]);
        }
        cmd.args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "fast",
            "-crf",
            "18",
        ]);
        cmd.arg(&output_path);
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn ffmpeg for video encoding to {}", output_path.display()))?;
        let stdin = child.stdin.take().context("open ffmpeg stdin pipe")?;
        let stderr = child.stderr.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                let text = String::from_utf8_lossy(&buf);
                let len = text.len();
                if len > 4096 {
                    text[text.floor_char_boundary(len - 4096)..].to_owned()
                } else {
                    text.into_owned()
                }
            })
        });

        let pb = ProgressBar::new(total_frames);
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({percent}%) ETA: {eta}")
                .unwrap()
                .progress_chars("#>-"),
        );
        (Some(stdin), Some(child), stderr, Some(pb))
    } else {
        (None, None, None, None)
    };

    let mut target_image = Image::new_uninit(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    target_image.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING
        | TextureUsages::COPY_DST
        | TextureUsages::COPY_SRC
        | TextureUsages::RENDER_ATTACHMENT;

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .build()
            .disable::<WinitPlugin>()
            .set(bevy::log::LogPlugin {
                level: bevy::log::Level::WARN,
                filter: "bevy_render::renderer=info,naga=warn,wgpu_hal::vulkan::conv=error"
                    .to_owned(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            }),
    )
    .add_plugins((
        ScheduleRunnerPlugin::default(),
        background::BackgroundPlugin,
        ExtractResourcePlugin::<Ready>::default(),
    ));

    let target_handle = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(target_image);

    let exporter = Exporter {
        width,
        height,
        fps,
        total_frames,
        current_frame: 0,
        dump_frame,
        output_path,
        target: target_handle,
        ffmpeg_stdin,
        ffmpeg_child,
        ffmpeg_stderr,
        progress_bar,
        started: false,
    };

    prepared.insert_into(&mut app);
    app.insert_resource(exporter)
        .add_observer(on_frame_captured)
        .add_systems(Startup, (setup_export_camera, piano_roll::setup, hud::setup))
        .add_systems(
            Update,
            (
                update_export,
                (background::resize, background::update, hud::update, draw)
                    .chain()
                    .after(update_export)
                    .after(trigger_screenshots),
            ),
        );

    app.sub_app_mut(RenderApp)
        .add_systems(Render, wait_for_gpu.in_set(RenderSet::Cleanup));

    ensure!(
        app.run() == AppExit::Success,
        "export exited after a rendering or encoding error"
    );
    Ok(())
}
