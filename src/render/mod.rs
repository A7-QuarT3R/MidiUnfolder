pub mod export;
pub(crate) mod background;
mod hud;
mod percussion;
mod piano_roll;
pub mod video_decoder;

use crate::{audio::sync::Transport, config::Config, core::midi::MidiSong};
use anyhow::{Context, Result, ensure};
use bevy::{
    core_pipeline::{
        bloom::{Bloom, BloomCompositeMode, BloomPrefilter},
        tonemapping::Tonemapping,
    },
    ecs::system::SystemParam,
    prelude::*,
    render::{
        Render, RenderApp, RenderSet,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::PipelineCache,
    },
    window::{
        Monitor, MonitorSelection, PrimaryMonitor, PrimaryWindow, WindowCloseRequested,
        WindowPosition, WindowResolution,
    },
};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Resource)]
pub(super) struct Scene {
    pub(super) cfg: Config,
    pub(super) melodic_tracks: Vec<(usize, usize)>,
    pub(super) perc_panel_left: f32,
    colors: Vec<LinearRgba>,
    palette: Vec<LinearRgba>,
    pub(super) accent: LinearRgba,
}
impl Scene {
    fn track_color(&self, track: usize) -> LinearRgba {
        self.colors[track]
    }

    fn perc_track_color(&self, info: &percussion::PercTrackInfo) -> LinearRgba {
        if info.is_main_track {
            self.colors
                .get(info.color_index)
                .copied()
                .unwrap_or_else(|| self.palette[0])
        } else {
            self.palette[info.color_index % self.palette.len().max(1)]
        }
    }
}
pub(super) fn rgba(s: &str) -> LinearRgba {
    Srgba::hex(s).expect("validated configuration color").into()
}

#[derive(Resource)]
pub(super) struct Canvas {
    w: f32,
    h: f32,
}
impl Canvas {
    fn unit(&self) -> f32 {
        (self.w / 1920.).min(self.h / 1080.)
    }
    fn track_metrics(&self, count: usize) -> (f32, f32) {
        let step = 19.5_f32.min(270. / count.max(1) as f32);
        (step, 16.0_f32.min(step * 0.88))
    }
    fn roll_top(&self) -> f32 {
        self.h * 0.16
    }
}
#[derive(Resource, Default, PartialEq)]
pub(super) struct Playhead {
    sec: f64,
    quarter: f64,
    bar: u64,
    beat: u8,
    sub: u32,
    seek_serial: u64,
}

#[derive(SystemParam)]
pub(super) struct FrameView<'w> {
    canvas: Res<'w, Canvas>,
    head: Res<'w, Playhead>,
    song: Res<'w, MidiSong>,
    scene: Res<'w, Scene>,
    index: Res<'w, piano_roll::RollIndex>,
    percussion: Res<'w, percussion::PercussionIndex>,
}

#[derive(Resource, Clone, ExtractResource, Default)]
pub(super) struct Ready(pub(super) Arc<AtomicBool>);
fn wait_for_gpu(
    cache: Res<PipelineCache>,
    blur_job: Option<Res<background::BlurJob>>,
    blur_scratch: Option<Res<background::BlurScratch>>,
    ready: Res<Ready>,
    mut frames: Local<u32>,
) {
    if ready.0.load(Ordering::Relaxed) {
        return;
    }
    if cache.waiting_pipelines().next().is_none()
        && background::is_blur_ready(blur_job.as_deref(), blur_scratch.as_deref())
    {
        *frames += 1;
    } else {
        *frames = 0;
    }
    if *frames >= 4 {
        ready.0.store(true, Ordering::Release);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Bevy injects keyboard, window close events, audio transport, and playhead resources"
)]
fn controls(
    keys: Res<ButtonInput<KeyCode>>,
    ready: Res<Ready>,
    mut started: Local<bool>,
    mut transport: NonSendMut<Transport>,
    song: Res<MidiSong>,
    mut head: ResMut<Playhead>,
    mut exit: EventWriter<AppExit>,
    mut window_close: EventReader<WindowCloseRequested>,
) {
    if keys.just_pressed(KeyCode::Escape) || !window_close.is_empty() {
        window_close.clear();
        exit.write(AppExit::Success);
        return;
    }
    if !*started && ready.0.load(Ordering::Acquire) {
        *started = true;
        transport.set_playing(true);
    }
    let pos = transport.position();
    let mut target = None;
    if keys.just_pressed(KeyCode::ArrowLeft) {
        target = Some(pos - 5.);
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        target = Some(pos + 5.);
    }
    let restart = keys.just_pressed(KeyCode::KeyR);
    let toggle = keys.just_pressed(KeyCode::Space);
    if restart || (toggle && pos >= transport.duration) {
        target = Some(0.);
    }
    if let Some(t) = target
        && let Err(err) = transport.seek(t)
    {
        eprintln!("MidiUnfolder: {err:#}");
        exit.write(AppExit::error());
        return;
    }
    if restart {
        transport.set_playing(true);
        *started = true;
    } else if toggle {
        let play = !transport.playing;
        transport.set_playing(play);
        *started = true;
    }
    let sec = transport.position();
    if sec >= transport.duration {
        transport.set_playing(false);
    }
    let (bar, beat, sub) = song.timing.sec_to_bbt(sec);
    head.set_if_neq(Playhead {
        sec,
        quarter: song.timing.sec_to_quarter(sec),
        bar,
        beat,
        sub,
        seek_serial: transport.seek_serial,
    });
}

pub(super) fn fit_preview_window(
    mut done: Local<bool>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
    monitor: Option<Single<&Monitor, With<PrimaryMonitor>>>,
    scene: Res<Scene>,
) {
    if *done {
        return;
    }
    let Some(mon) = monitor else {
        return;
    };
    *done = true;
    let target_w = scene.cfg.general.width.max(1) as f32;
    let target_h = scene.cfg.general.height.max(1) as f32;
    let max_w = (mon.physical_width as f32 * 0.90).max(320.0);
    let max_h = (mon.physical_height as f32 * 0.86).max(240.0);
    let fit_scale = (max_w / target_w).min(max_h / target_h);
    if fit_scale < 1.0 {
        let w = (target_w * fit_scale).round().max(160.0);
        let h = (target_h * fit_scale).round().max(120.0);
        window.resolution.set(w, h);
        window.position.center(MonitorSelection::Primary);
    }
}

pub(super) fn resize(win: Single<&Window, With<PrimaryWindow>>, mut canvas: ResMut<Canvas>) {
    let (w, h) = (win.width(), win.height());
    if w > 0. && h > 0. && (canvas.w != w || canvas.h != h) {
        *canvas = Canvas { w, h };
    }
}
pub(super) fn spawn_camera(
    commands: &mut Commands,
    scene: &Scene,
    target: bevy::render::camera::RenderTarget,
) {
    let mut camera = commands.spawn((
        Camera2d,
        Camera {
            hdr: true,
            target,
            clear_color: ClearColorConfig::Custom(Color::BLACK),
            ..default()
        },
        Tonemapping::None,
        Msaa::Off,
    ));
    if scene.cfg.visual.bloom_intensity > 0. {
        camera.insert(Bloom {
            intensity: scene.cfg.visual.bloom_intensity,
            composite_mode: BloomCompositeMode::Additive,
            prefilter: BloomPrefilter {
                threshold: 0.95,
                threshold_softness: 0.15,
            },
            ..Bloom::NATURAL
        });
    }
}

pub(super) fn camera(mut commands: Commands, scene: Res<Scene>) {
    spawn_camera(&mut commands, &scene, bevy::render::camera::RenderTarget::default());
}
pub(super) fn draw(
    view: FrameView,
    roll_handle: Res<piano_roll::BatchMesh>,
    hud_handle: Res<piano_roll::HudBatchMesh>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut previous: Local<Option<(u64, u32, u32)>>,
) {
    let FrameView {
        canvas,
        head,
        song,
        scene,
        index,
        percussion,
    } = view;
    let key = (head.sec.to_bits(), canvas.w.to_bits(), canvas.h.to_bits());
    if *previous == Some(key) {
        return;
    }
    *previous = Some(key);
    if let Some(mesh) = meshes.get_mut(&roll_handle.0) {
        let mut batch = piano_roll::Batch::take(mesh, &canvas);
        piano_roll::draw(&mut batch, &canvas, &song, &scene, &index, &head);
        batch.finish(mesh);
    }
    if let Some(hud_mesh) = meshes.get_mut(&hud_handle.0) {
        let mut hud_batch = piano_roll::Batch::take(hud_mesh, &canvas);
        let dash = hud::draw(&mut hud_batch, &canvas, &song, &scene, &index, &percussion, &head);
        percussion::draw(&mut hud_batch, &canvas, &scene, &percussion, &head, dash);
        hud_batch.finish(hud_mesh);
    }
}

enum FontSlot {
    Own(Font),
    ReuseHud,
    ReuseNunito,
}

struct PreparedScene {
    pub font_path: PathBuf,
    pub latin_font_path: PathBuf,
    hud_font: Font,
    nunito_font: FontSlot,
    nunito_extralight: FontSlot,
    pub song: MidiSong,
    bg: background::BackgroundInput,
    pub scene: Scene,
    index: piano_roll::RollIndex,
    perc_index: percussion::PercussionIndex,
    pub canvas: Canvas,
}

impl PreparedScene {
    pub fn load(cfg: Config) -> Result<Self> {
        let song = MidiSong::load_with_bpm(
            &cfg.general.midi,
            cfg.general.ignore_percussion_ch10,
            cfg.general.bpm,
        )?
        .into_without_ignored_tracks(
            &cfg.general.ignored_tracks,
            cfg.general.ignore_percussion_ch10,
        );

        let font_path = cfg.general.resolve_font()?;
        let hud_bytes =
            fs::read(&font_path).with_context(|| format!("read font {}", font_path.display()))?;
        let hud_font = Font::try_from_bytes(hud_bytes)
            .map_err(|e| anyhow::anyhow!("invalid TTF/OTF {}: {e:?}", font_path.display()))?;

        let latin_font_path = cfg.general.resolve_nunito_font()?;
        let nunito_font = if latin_font_path == font_path {
            FontSlot::ReuseHud
        } else {
            let bytes = fs::read(&latin_font_path)
                .with_context(|| format!("read font {}", latin_font_path.display()))?;
            FontSlot::Own(Font::try_from_bytes(bytes).map_err(|e| {
                anyhow::anyhow!("invalid TTF/OTF {}: {e:?}", latin_font_path.display())
            })?)
        };

        let nunito_extralight_path = cfg
            .general
            .resolve_nunito_extralight_font()
            .unwrap_or_else(|_| latin_font_path.clone());
        let nunito_extralight = if nunito_extralight_path == font_path {
            FontSlot::ReuseHud
        } else if nunito_extralight_path == latin_font_path {
            FontSlot::ReuseNunito
        } else if let Ok(bytes) = fs::read(&nunito_extralight_path) {
            FontSlot::Own(Font::try_from_bytes(bytes).map_err(|e| {
                anyhow::anyhow!(
                    "invalid TTF/OTF {}: {e:?}",
                    nunito_extralight_path.display()
                )
            })?)
        } else {
            FontSlot::ReuseNunito
        };

        let bg = background::BackgroundInput::load(&cfg)?;
        let tracks: Vec<usize> = song
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_effective())
            .map(|(i, _)| i)
            .collect();
        let melodic_tracks: Vec<(usize, usize)> = tracks
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, track)| {
                !cfg.is_track_percussion_hud(song.tracks[track].is_ch10_only(), track)
            })
            .collect();
        let perc_panel_left = hud::perc_panel_left_norm(&song);
        let palette = bg
            .palette
            .as_ref()
            .filter(|p| !p.is_empty())
            .cloned()
            .unwrap_or_else(|| cfg.visual.track_colors.iter().map(|s| rgba(s)).collect());
        let mut colors = vec![palette[0]; song.tracks.len()];
        for (i, &track) in tracks.iter().enumerate() {
            colors[track] = palette[i % palette.len()];
        }
        let accent = rgba(&cfg.visual.progress_bar_color);
        let index = piano_roll::RollIndex::new(&song, &cfg);
        let perc_index = percussion::PercussionIndex::build(&song, &cfg)?;
        let canvas = Canvas {
            w: cfg.general.width as f32,
            h: cfg.general.height as f32,
        };
        let scene = Scene {
            cfg,
            melodic_tracks,
            perc_panel_left,
            colors,
            palette,
            accent,
        };
        Ok(Self {
            font_path,
            latin_font_path,
            hud_font,
            nunito_font,
            nunito_extralight,
            song,
            bg,
            scene,
            index,
            perc_index,
            canvas,
        })
    }

    pub fn insert_into(self, app: &mut App) {
        let (hud_handle, nunito_handle, extralight_handle) = {
            let mut fonts = app.world_mut().resource_mut::<Assets<Font>>();
            let hud_handle = fonts.add(self.hud_font);
            let nunito_handle = match self.nunito_font {
                FontSlot::Own(f) => fonts.add(f),
                FontSlot::ReuseHud | FontSlot::ReuseNunito => hud_handle.clone(),
            };
            let extralight_handle = match self.nunito_extralight {
                FontSlot::Own(f) => fonts.add(f),
                FontSlot::ReuseHud => hud_handle.clone(),
                FontSlot::ReuseNunito => nunito_handle.clone(),
            };
            (hud_handle, nunito_handle, extralight_handle)
        };

        app.init_resource::<Ready>()
            .init_resource::<Playhead>()
            .insert_resource(self.canvas)
            .insert_resource(self.scene)
            .insert_resource(self.index)
            .insert_resource(self.perc_index)
            .insert_resource(self.song)
            .insert_resource(self.bg)
            .insert_resource(hud::HudFont(hud_handle))
            .insert_resource(hud::NunitoFont(nunito_handle))
            .insert_resource(hud::NunitoExtraLightFont(extralight_handle));
    }
}

pub fn preview(cfg: Config) -> Result<()> {
    let prepared = PreparedScene::load(cfg)?;
    let transport = Transport::open(
        &prepared.scene.cfg.general.audio,
        prepared.song.duration_sec,
    )?;
    let window = Window {
        title: format!(
            "MidiUnfolder | {}",
            prepared.scene.cfg.general.display_title()
        ),
        resolution: WindowResolution::new(prepared.canvas.w, prepared.canvas.h)
            .with_scale_factor_override(1.),
        position: WindowPosition::Centered(MonitorSelection::Primary),
        ..default()
    };
    println!(
        "Preview: {}  |  {} notes  |  {:.3} s",
        prepared.scene.cfg.general.display_title(),
        prepared.song.notes.len(),
        transport.duration
    );
    println!(
        "HUD fonts: Latin={} | CJK={}\nSpace  play/pause    Left/Right  seek 5 s    R  restart    Esc  close",
        prepared.latin_font_path.display(),
        prepared.font_path.display()
    );
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(bevy::log::LogPlugin {
                level: bevy::log::Level::WARN,
                filter: "bevy_render::renderer=info,naga=warn,wgpu_hal::vulkan::conv=error"
                    .to_owned(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(window),
                ..default()
            }),
    )
    .add_plugins((
        background::BackgroundPlugin,
        ExtractResourcePlugin::<Ready>::default(),
    ));
    prepared.insert_into(&mut app);
    app.insert_non_send_resource(transport)
        .add_systems(Startup, (camera, piano_roll::setup, hud::setup))
        .add_systems(
            Update,
            (
                (fit_preview_window, resize, controls).chain(),
                (background::resize, background::update, hud::update, draw),
            )
                .chain(),
        );
    app.sub_app_mut(RenderApp)
        .add_systems(Render, wait_for_gpu.in_set(RenderSet::Cleanup));
    ensure!(
        app.run() == AppExit::Success,
        "preview exited after a rendering or playback error"
    );
    Ok(())
}
