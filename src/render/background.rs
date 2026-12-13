use super::{
    Canvas, Playhead, Scene, rgba,
    video_decoder::{VideoPlayer, VideoSource},
};
use crate::{
    config::{BgMode, Config, Fit},
    core::color::{extract_material_from_hex_seeds, extract_material_from_rgba},
};
use anyhow::{Context, Result};
use bevy::{
    asset::{RenderAssetUsages, load_internal_asset, weak_handle},
    image::ImageSampler,
    prelude::*,
    reflect::TypePath,
    render::{
        Render, RenderApp, RenderSet,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        graph::CameraDriverLabel,
        render_asset::RenderAssets,
        render_graph::{Node, NodeRunError, RenderGraph, RenderGraphContext, RenderLabel},
        render_resource::{
            AddressMode, AsBindGroup, BindGroup, BindGroupEntries, BindGroupLayout,
            BindGroupLayoutEntries, CachedComputePipelineId, ComputePassDescriptor,
            ComputePipelineDescriptor, DynamicUniformBuffer, Extent3d, FilterMode, PipelineCache,
            Sampler, SamplerBindingType, SamplerDescriptor, ShaderRef, ShaderStages, ShaderType,
            StorageTextureAccess, TexelCopyBufferLayout, Texture, TextureDescriptor,
            TextureDimension, TextureFormat, TextureSampleType, TextureUsages, TextureView,
            TextureViewDescriptor,
            binding_types::{sampler, texture_2d, texture_storage_2d, uniform_buffer},
        },
        renderer::{RenderContext, RenderDevice, RenderQueue},
        texture::GpuImage,
    },
    sprite::{Material2d, Material2dPlugin},
};
use std::sync::Arc;

const SHADER: Handle<Shader> = weak_handle!("a716ee34-4f2f-4b38-846a-322bd3bb9870");
const BLUR_SHADER: Handle<Shader> = weak_handle!("d49b814a-3b6e-4c12-90ab-72d445f8102b");

#[derive(RenderLabel, Debug, Hash, PartialEq, Eq, Clone)]
struct BackgroundBlurLabel;

// encase generates private layout-check routines for every field of a ShaderType.
#[allow(dead_code)]
mod layout {
    use super::*;
    #[derive(Clone, Copy, ShaderType, Debug)]
    pub(super) struct Uniform {
        pub solid: Vec4,
        pub top: Vec4,
        pub bottom: Vec4,
        pub tint: Vec4,
        pub view: Vec4,
        pub fx: Vec4,
        pub direction: Vec4,
    }

    #[derive(Clone, Copy, ShaderType, Debug)]
    pub(super) struct BlurUniform {
        pub solid: Vec4,
        pub sigma_texel: Vec2,
        pub direction: IVec2,
        pub half_radius: IVec2,
        pub flags: UVec2,
    }
}
use layout::{BlurUniform, Uniform};
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct BackgroundMaterial {
    #[uniform(0)]
    params: Uniform,
    #[texture(1)]
    #[sampler(2)]
    image: Handle<Image>,
}
impl Material2d for BackgroundMaterial {
    fn fragment_shader() -> ShaderRef {
        SHADER.clone().into()
    }
}

#[derive(Resource)]
pub(super) struct BackgroundInput {
    width: u32,
    height: u32,
    poster: Vec<u8>,
    pub video: Option<VideoPlayer>,
    pub palette: Option<Vec<LinearRgba>>,
}

fn material_hex_to_linear(hexes: [String; 6]) -> Vec<LinearRgba> {
    hexes.into_iter().map(|s| rgba(&s)).collect()
}

/// Loads a compact RGBA8 thumbnail for Image/Video backgrounds so TUI palette switching can
/// cache pixel samples per source file without re-decoding or spawning FFmpeg on each keypress.
pub(crate) fn load_background_thumbnail_rgba(
    bg: &crate::config::Background,
    fps: u32,
) -> Option<Vec<u8>> {
    match bg.mode {
        BgMode::Image if bg.source.is_file() => {
            let bitmap = image::open(&bg.source).ok()?;
            Some(bitmap.thumbnail(96, 96).to_rgba8().into_raw())
        }
        BgMode::Video if bg.source.is_file() => {
            let (_src, poster) = VideoSource::open(&bg.source, 320, 180, fps.max(1)).ok()?;
            Some(poster)
        }
        _ => None,
    }
}

/// Extracts a 6-color Material palette for any background configuration (`Image`, `Video`,
/// `Gradient`, or `Solid`) so the TUI preview and renderer share identical results.
pub(crate) fn extract_background_material_hex_cached(
    cfg: &Config,
    cached_rgba: Option<&[u8]>,
) -> [String; 6] {
    let bg = &cfg.background;
    let style = cfg.visual.material_style;
    match bg.mode {
        BgMode::Image | BgMode::Video => {
            if let Some(rgba) = cached_rgba {
                return extract_material_from_rgba(rgba, style);
            }
            if let Some(rgba) = load_background_thumbnail_rgba(bg, cfg.general.fps) {
                return extract_material_from_rgba(&rgba, style);
            }
        }
        BgMode::Solid => {
            return extract_material_from_hex_seeds(&[&bg.solid_color], style);
        }
        BgMode::Gradient => {}
    }
    extract_material_from_hex_seeds(&[&bg.gradient_top, &bg.gradient_bottom], style)
}

impl BackgroundInput {
    pub fn load(cfg: &Config) -> Result<Self> {
        let bg = &cfg.background;
        let (width, height, poster, video, palette) = match bg.mode {
            BgMode::Image => {
                let rgba = image::open(&bg.source)
                    .with_context(|| format!("open background image {}", bg.source.display()))?
                    .into_rgba8();
                let (w, h) = (rgba.width(), rgba.height());
                let raw = rgba.into_raw();
                let palette = cfg.visual.auto_track_colors.then(|| {
                    material_hex_to_linear(extract_material_from_rgba(
                        &raw,
                        cfg.visual.material_style,
                    ))
                });
                (w, h, raw, None, palette)
            }
            BgMode::Video => {
                let (src, poster) = VideoSource::open(
                    &bg.source,
                    cfg.general.width,
                    cfg.general.height,
                    cfg.general.fps,
                )?;
                let (w, h) = (src.width, src.height);
                let first = src.frame_at(0.0, bg.video_playback_rate, bg.video_offset_sec);
                let palette = cfg.visual.auto_track_colors.then(|| {
                    material_hex_to_linear(extract_material_from_rgba(
                        &poster,
                        cfg.visual.material_style,
                    ))
                });
                (
                    w,
                    h,
                    poster,
                    Some(VideoPlayer::new(src, bg.video_loop, first)?),
                    palette,
                )
            }
            BgMode::Solid => {
                let palette = cfg.visual.auto_track_colors.then(|| {
                    material_hex_to_linear(extract_material_from_hex_seeds(
                        &[&bg.solid_color],
                        cfg.visual.material_style,
                    ))
                });
                (1, 1, vec![255; 4], None, palette)
            }
            BgMode::Gradient => {
                let palette = cfg.visual.auto_track_colors.then(|| {
                    material_hex_to_linear(extract_material_from_hex_seeds(
                        &[&bg.gradient_top, &bg.gradient_bottom],
                        cfg.visual.material_style,
                    ))
                });
                (1, 1, vec![255; 4], None, palette)
            }
        };
        Ok(Self {
            width,
            height,
            poster,
            video,
            palette,
        })
    }
}

#[derive(Resource, Default, Clone, ExtractResource)]
pub(super) struct Upload {
    texture: Handle<Image>,
    version: u64,
    pixels: Option<Arc<Vec<u8>>>,
}

#[derive(Resource, Clone, ExtractResource, Default)]
pub(super) struct BlurJob {
    pub enabled: bool,
    pub source_image: Handle<Image>,
    pub target_image: Handle<Image>,
    pub solid_linear: Vec4,
    pub src_size: UVec2,
    pub mip_sizes: Vec<UVec2>,
    pub out_size: UVec2,
    pub sigma_pass: Vec2,
    pub half_radius: IVec2,
    pub generation: u64,
}

const MAX_PYRAMID_LEVELS: usize = 7;
const MIN_PYRAMID_DIM: u32 = 16;
const MAX_SIGMA_PER_LEVEL: f32 = 6.5;
const MAX_HALF_RADIUS: i32 = 48;

fn sigma_src_texels(
    src_w: u32,
    src_h: u32,
    view_w: f32,
    view_h: f32,
    blur_radius: f32,
    fit: Fit,
) -> Vec2 {
    let src_w = src_w.max(1) as f32;
    let src_h = src_h.max(1) as f32;
    let vw = view_w.max(1.0);
    let vh = view_h.max(1.0);
    let ratio = (vw / vh) / (src_w / src_h);
    let scale = match fit {
        Fit::Cover => Vec2::new(ratio.min(1.0), (1.0 / ratio).min(1.0)),
        Fit::Contain => Vec2::new(ratio.max(1.0), (1.0 / ratio).max(1.0)),
        Fit::Stretch => Vec2::ONE,
    };
    // `blur_radius` is authored in canonical 1080p short-edge pixels so window auto-fitting
    // in `preview` and 720p/1080p/2K/4K exports preserve identical visual blur strength.
    let blur_px = blur_radius.max(0.0) * (vw.min(vh) / 1080.0);
    Vec2::new(
        blur_px * (src_w * scale.x / vw),
        blur_px * (src_h * scale.y / vh),
    )
}

fn pass_params_for_level(sigma_src: Vec2, mip_count: usize) -> (Vec2, IVec2) {
    let div = (1_u32 << mip_count) as f32;
    // Account for implicit variance from Jimenez anti-aliased downsamples (~0.185) and
    // 4-tap Cubic B-Spline reconstruction (~0.333) so octave switches stay seamless.
    let implicit_var = if mip_count > 0 { 0.52_f32 } else { 0.0_f32 };
    let sigma_pass = Vec2::new(
        ((sigma_src.x / div).powi(2) - implicit_var).max(0.0).sqrt(),
        ((sigma_src.y / div).powi(2) - implicit_var).max(0.0).sqrt(),
    );
    let to_radius = |s: f32| -> i32 {
        if s > 0.05 {
            (s * 2.8).ceil().clamp(1.0, MAX_HALF_RADIUS as f32) as i32
        } else {
            0
        }
    };
    let half_radius = IVec2::new(to_radius(sigma_pass.x), to_radius(sigma_pass.y));
    (sigma_pass, half_radius)
}

#[derive(Debug, PartialEq)]
struct BlurPlan {
    mip_sizes: Vec<UVec2>,
    out_size: UVec2,
    sigma_pass: Vec2,
    half_radius: IVec2,
    use_bspline: bool,
}

impl BlurPlan {
    fn compute(
        src_w: u32,
        src_h: u32,
        view_w: f32,
        view_h: f32,
        blur_radius: f32,
        fit: Fit,
    ) -> Self {
        let src_w = src_w.max(1);
        let src_h = src_h.max(1);
        let sigma_src = sigma_src_texels(src_w, src_h, view_w, view_h, blur_radius, fit);

        let mut mip_sizes = Vec::new();
        let mut w = src_w;
        let mut h = src_h;
        let mut div = 1.0_f32;
        let max_sigma = sigma_src.x.max(sigma_src.y);
        while mip_sizes.len() < MAX_PYRAMID_LEVELS
            && (max_sigma / div) > MAX_SIGMA_PER_LEVEL
            && w >= MIN_PYRAMID_DIM * 2
            && h >= MIN_PYRAMID_DIM * 2
        {
            w = w.div_ceil(2);
            h = h.div_ceil(2);
            div *= 2.0;
            mip_sizes.push(UVec2::new(w, h));
        }

        let out_size = mip_sizes.last().copied().unwrap_or(UVec2::new(src_w, src_h));
        let use_bspline = !mip_sizes.is_empty();
        let (sigma_pass, half_radius) = pass_params_for_level(sigma_src, mip_sizes.len());
        Self {
            mip_sizes,
            out_size,
            sigma_pass,
            half_radius,
            use_bspline,
        }
    }

    /// Recomputes `(sigma_pass, half_radius)` for an already-allocated pyramid depth so live
    /// window resizing never mutates or invalidates the `RENDER_WORLD` output texture.
    fn sigma_for_fixed_pyramid(
        src_w: u32,
        src_h: u32,
        mip_count: usize,
        view_w: f32,
        view_h: f32,
        blur_radius: f32,
        fit: Fit,
    ) -> (Vec2, IVec2) {
        let sigma_src = sigma_src_texels(src_w, src_h, view_w, view_h, blur_radius, fit);
        pass_params_for_level(sigma_src, mip_count)
    }
}

#[derive(Resource)]
struct BlurPipelines {
    layout: BindGroupLayout,
    sampler: Sampler,
    downsample: CachedComputePipelineId,
    gaussian: CachedComputePipelineId,
}

impl FromWorld for BlurPipelines {
    fn from_world(world: &mut World) -> Self {
        let render_device = world.resource::<RenderDevice>();
        let pipeline_cache = world.resource::<PipelineCache>();
        let layout = render_device.create_bind_group_layout(
            "bg_blur_bind_group_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<BlurUniform>(true),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        );
        let sampler = render_device.create_sampler(&SamplerDescriptor {
            label: Some("bg_blur_sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            ..default()
        });
        let downsample = pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("bg_blur_downsample".into()),
            layout: vec![layout.clone()],
            push_constant_ranges: Vec::new(),
            shader: BLUR_SHADER.clone(),
            shader_defs: Vec::new(),
            entry_point: "downsample".into(),
            zero_initialize_workgroup_memory: false,
        });
        let gaussian = pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("bg_blur_gaussian_1d".into()),
            layout: vec![layout.clone()],
            push_constant_ranges: Vec::new(),
            shader: BLUR_SHADER.clone(),
            shader_defs: Vec::new(),
            entry_point: "gaussian_1d".into(),
            zero_initialize_workgroup_memory: false,
        });
        Self {
            layout,
            sampler,
            downsample,
            gaussian,
        }
    }
}

struct BlurStep {
    is_downsample: bool,
    size: UVec2,
    bind_group: BindGroup,
    uniform_offset: u32,
}

#[derive(Resource)]
pub(super) struct BlurScratch {
    cached_mip_sizes: Vec<UVec2>,
    cached_out_size: UVec2,
    last_rendered: Option<(u64, u64)>,
    mips: Vec<(Texture, TextureView)>,
    ping: Option<(Texture, TextureView)>,
    uniforms: DynamicUniformBuffer<BlurUniform>,
    steps: Vec<BlurStep>,
    pending: bool,
}

impl FromWorld for BlurScratch {
    fn from_world(world: &mut World) -> Self {
        let alignment = world
            .resource::<RenderDevice>()
            .limits()
            .min_uniform_buffer_offset_alignment as u64;
        let mut uniforms = DynamicUniformBuffer::new_with_alignment(alignment);
        uniforms.set_label(Some("bg_blur_uniforms"));
        Self {
            cached_mip_sizes: Vec::new(),
            cached_out_size: UVec2::ZERO,
            last_rendered: None,
            mips: Vec::new(),
            ping: None,
            uniforms,
            steps: Vec::new(),
            pending: false,
        }
    }
}

pub(super) fn is_blur_ready(job: Option<&BlurJob>, scratch: Option<&BlurScratch>) -> bool {
    let Some(job) = job else {
        return true;
    };
    if !job.enabled {
        return true;
    }
    scratch.is_some_and(|s| s.last_rendered.is_some())
}

fn create_blur_texture(device: &RenderDevice, label: &'static str, size: UVec2) -> (Texture, TextureView) {
    let tex = device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: size.x.max(1),
            height: size.y.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba16Float,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    let view = tex.create_view(&TextureViewDescriptor::default());
    (tex, view)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Render-world preparation reads GPU images, pipeline cache, and BlurJob state"
)]
fn prepare_blur(
    job: Option<Res<BlurJob>>,
    upload: Option<Res<Upload>>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    cache: Res<PipelineCache>,
    pipelines: Res<BlurPipelines>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    mut scratch: ResMut<BlurScratch>,
) {
    let Some(job) = job else {
        scratch.pending = false;
        return;
    };
    if !job.enabled {
        scratch.pending = false;
        return;
    }
    if cache.get_compute_pipeline(pipelines.downsample).is_none()
        || cache.get_compute_pipeline(pipelines.gaussian).is_none()
    {
        scratch.pending = false;
        return;
    }
    let Some(src_gpu) = gpu_images.get(&job.source_image) else {
        scratch.pending = false;
        return;
    };
    let Some(dst_gpu) = gpu_images.get(&job.target_image) else {
        scratch.pending = false;
        return;
    };
    if dst_gpu.size.width != job.out_size.x || dst_gpu.size.height != job.out_size.y {
        scratch.pending = false;
        return;
    }

    let upload_ver = upload.as_ref().map_or(0, |u| u.version);
    if scratch.last_rendered == Some((job.generation, upload_ver)) {
        scratch.pending = false;
        return;
    }

    if scratch.cached_mip_sizes != job.mip_sizes
        || scratch.cached_out_size != job.out_size
        || scratch.ping.is_none()
    {
        scratch.mips = job
            .mip_sizes
            .iter()
            .map(|&sz| create_blur_texture(&render_device, "bg_blur_mip", sz))
            .collect();
        scratch.ping = Some(create_blur_texture(
            &render_device,
            "bg_blur_ping",
            job.out_size,
        ));
        scratch.cached_mip_sizes.clone_from(&job.mip_sizes);
        scratch.cached_out_size = job.out_size;
    }

    scratch.uniforms.clear();
    let mut step_meta: Vec<(bool, UVec2, u32)> = Vec::with_capacity(job.mip_sizes.len() + 2);
    for (idx, &sz) in job.mip_sizes.iter().enumerate() {
        let off = scratch.uniforms.push(&BlurUniform {
            solid: job.solid_linear,
            sigma_texel: Vec2::ZERO,
            direction: IVec2::ZERO,
            half_radius: IVec2::ZERO,
            flags: UVec2::new(u32::from(idx == 0), 0),
        });
        step_meta.push((true, sz, off));
    }
    let h_is_linear = u32::from(job.mip_sizes.is_empty());
    let off_h = scratch.uniforms.push(&BlurUniform {
        solid: job.solid_linear,
        sigma_texel: job.sigma_pass,
        direction: IVec2::new(1, 0),
        half_radius: job.half_radius,
        flags: UVec2::new(h_is_linear, 0),
    });
    step_meta.push((false, job.out_size, off_h));

    let off_v = scratch.uniforms.push(&BlurUniform {
        solid: job.solid_linear,
        sigma_texel: job.sigma_pass,
        direction: IVec2::new(0, 1),
        half_radius: job.half_radius,
        flags: UVec2::new(0, 0),
    });
    step_meta.push((false, job.out_size, off_v));

    scratch.uniforms.write_buffer(&render_device, &render_queue);
    let Some(uniform_binding) = scratch.uniforms.binding() else {
        scratch.pending = false;
        return;
    };

    let ping_view = &scratch.ping.as_ref().unwrap().1;
    let mip_count = scratch.mips.len();
    let mut steps = Vec::with_capacity(step_meta.len());

    for (idx, &(is_downsample, size, uniform_offset)) in step_meta.iter().enumerate() {
        let (src_view, dst_view): (&TextureView, &TextureView) = if is_downsample {
            let s = if idx == 0 {
                &src_gpu.texture_view
            } else {
                &scratch.mips[idx - 1].1
            };
            (s, &scratch.mips[idx].1)
        } else if idx == mip_count {
            let s = if mip_count == 0 {
                &src_gpu.texture_view
            } else {
                &scratch.mips[mip_count - 1].1
            };
            (s, ping_view)
        } else {
            (ping_view, &dst_gpu.texture_view)
        };

        let bind_group = render_device.create_bind_group(
            "bg_blur_step",
            &pipelines.layout,
            &BindGroupEntries::sequential((
                uniform_binding.clone(),
                src_view,
                &pipelines.sampler,
                dst_view,
            )),
        );
        steps.push(BlurStep {
            is_downsample,
            size,
            bind_group,
            uniform_offset,
        });
    }

    scratch.steps = steps;
    scratch.last_rendered = Some((job.generation, upload_ver));
    scratch.pending = true;
}

#[derive(Default)]
struct BackgroundBlurNode;

impl Node for BackgroundBlurNode {
    fn run<'w>(
        &self,
        _graph: &mut RenderGraphContext,
        render_context: &mut RenderContext<'w>,
        world: &'w World,
    ) -> Result<(), NodeRunError> {
        let scratch = world.resource::<BlurScratch>();
        if !scratch.pending {
            return Ok(());
        }
        let pipelines = world.resource::<BlurPipelines>();
        let cache = world.resource::<PipelineCache>();
        let Some(down_pipe) = cache.get_compute_pipeline(pipelines.downsample) else {
            return Ok(());
        };
        let Some(gauss_pipe) = cache.get_compute_pipeline(pipelines.gaussian) else {
            return Ok(());
        };
        let encoder = render_context.command_encoder();
        for step in &scratch.steps {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some(if step.is_downsample {
                    "bg_blur_downsample"
                } else {
                    "bg_blur_gaussian_1d"
                }),
                timestamp_writes: None,
            });
            pass.set_pipeline(if step.is_downsample {
                down_pipe
            } else {
                gauss_pipe
            });
            pass.set_bind_group(0, &step.bind_group, &[step.uniform_offset]);
            pass.dispatch_workgroups(step.size.x.div_ceil(8), step.size.y.div_ceil(8), 1);
        }
        Ok(())
    }
}

pub(super) struct BackgroundPlugin;
impl Plugin for BackgroundPlugin {
    fn build(&self, app: &mut App) {
        load_internal_asset!(
            app,
            SHADER,
            "../../assets/shaders/background.wgsl",
            Shader::from_wgsl
        );
        load_internal_asset!(
            app,
            BLUR_SHADER,
            "../../assets/shaders/background_blur.wgsl",
            Shader::from_wgsl
        );
        app.add_plugins((
            Material2dPlugin::<BackgroundMaterial>::default(),
            ExtractResourcePlugin::<Upload>::default(),
            ExtractResourcePlugin::<BlurJob>::default(),
        ))
        .init_resource::<Upload>()
        .init_resource::<BlurJob>()
        .add_systems(Startup, setup);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app.add_systems(
            Render,
            (
                upload_video.in_set(RenderSet::PrepareBindGroups),
                prepare_blur
                    .in_set(RenderSet::PrepareBindGroups)
                    .after(upload_video),
            ),
        );
        let mut graph = render_app.world_mut().resource_mut::<RenderGraph>();
        graph.add_node(BackgroundBlurLabel, BackgroundBlurNode);
        graph.add_node_edge(BackgroundBlurLabel, CameraDriverLabel);
    }

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<BlurPipelines>()
            .init_resource::<BlurScratch>();
    }
}

#[derive(Component)]
pub(super) struct Backdrop;

#[expect(
    clippy::too_many_arguments,
    reason = "Bevy injects each startup resource and asset store"
)]
fn setup(
    mut commands: Commands,
    scene: Res<Scene>,
    canvas: Res<Canvas>,
    mut input: ResMut<BackgroundInput>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<BackgroundMaterial>>,
    mut upload: ResMut<Upload>,
    mut blur_job: ResMut<BlurJob>,
) {
    let bg = &scene.cfg.background;
    let extent = Extent3d {
        width: input.width,
        height: input.height,
        depth_or_array_layers: 1,
    };
    let source_texture = images.add(Image::new(
        extent,
        TextureDimension::D2,
        std::mem::take(&mut input.poster),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    ));
    let color = |s: &str| Vec4::from_array(rgba(s).to_f32_array());
    let solid_linear = color(&bg.solid_color);
    let has_picture = matches!(bg.mode, BgMode::Image | BgMode::Video);
    let blur_enabled = has_picture && bg.blur_radius > 0.0;

    let (material_image, use_bspline) = if blur_enabled {
        let plan = BlurPlan::compute(
            input.width,
            input.height,
            canvas.w,
            canvas.h,
            bg.blur_radius,
            bg.fit,
        );
        let mut target_img = Image::new_uninit(
            Extent3d {
                width: plan.out_size.x,
                height: plan.out_size.y,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            TextureFormat::Rgba16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        target_img.sampler = ImageSampler::linear();
        target_img.texture_descriptor.usage =
            TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING;
        let target_handle = images.add(target_img);
        *blur_job = BlurJob {
            enabled: true,
            source_image: source_texture.clone(),
            target_image: target_handle.clone(),
            solid_linear,
            src_size: UVec2::new(input.width.max(1), input.height.max(1)),
            mip_sizes: plan.mip_sizes,
            out_size: plan.out_size,
            sigma_pass: plan.sigma_pass,
            half_radius: plan.half_radius,
            generation: 1,
        };
        (target_handle, plan.use_bspline)
    } else {
        *blur_job = BlurJob::default();
        (source_texture.clone(), false)
    };

    let radians = bg.gradient_angle_deg.to_radians();
    let params = Uniform {
        solid: solid_linear,
        top: color(&bg.gradient_top),
        bottom: color(&bg.gradient_bottom),
        tint: color(&bg.vignette_color),
        view: Vec4::new(
            canvas.w,
            canvas.h,
            input.width as f32 / input.height as f32,
            match bg.mode {
                BgMode::Solid => 0.,
                BgMode::Gradient => 1.,
                _ => 2.,
            },
        ),
        fx: Vec4::new(
            bg.dim_opacity,
            bg.vignette_strength,
            bg.blur_radius,
            match bg.fit {
                Fit::Cover => 0.,
                Fit::Contain => 1.,
                Fit::Stretch => 2.,
            },
        ),
        direction: Vec4::new(
            radians.sin(),
            -radians.cos(),
            if use_bspline { 1.0 } else { 0.0 },
            if blur_enabled { 1.0 } else { 0.0 },
        ),
    };
    upload.texture = source_texture;
    commands.spawn((
        Backdrop,
        Mesh2d(meshes.add(Rectangle::new(1., 1.))),
        MeshMaterial2d(materials.add(BackgroundMaterial {
            params,
            image: material_image,
        })),
        Transform::from_xyz(0., 0., -10.).with_scale(Vec3::new(canvas.w, canvas.h, 1.)),
    ));
}

pub(super) fn resize(
    canvas: Res<Canvas>,
    scene: Res<Scene>,
    mut blur_job: ResMut<BlurJob>,
    mut materials: ResMut<Assets<BackgroundMaterial>>,
    mut backdrop: Single<(&mut Transform, &MeshMaterial2d<BackgroundMaterial>), With<Backdrop>>,
) {
    if canvas.is_changed() {
        backdrop.0.scale = Vec3::new(canvas.w, canvas.h, 1.);
        if let Some(m) = materials.get_mut(&backdrop.1.0) {
            m.params.view.x = canvas.w;
            m.params.view.y = canvas.h;
            if blur_job.enabled {
                let bg = &scene.cfg.background;
                let (sigma_pass, half_radius) = BlurPlan::sigma_for_fixed_pyramid(
                    blur_job.src_size.x,
                    blur_job.src_size.y,
                    blur_job.mip_sizes.len(),
                    canvas.w,
                    canvas.h,
                    bg.blur_radius,
                    bg.fit,
                );
                if (sigma_pass - blur_job.sigma_pass).length_squared() > 1e-5
                    || half_radius != blur_job.half_radius
                {
                    blur_job.sigma_pass = sigma_pass;
                    blur_job.half_radius = half_radius;
                    blur_job.generation = blur_job.generation.wrapping_add(1).max(1);
                }
            }
        }
    }
}
pub(super) fn update(
    scene: Res<Scene>,
    head: Res<Playhead>,
    mut input: ResMut<BackgroundInput>,
    mut upload: ResMut<Upload>,
    mut exit: EventWriter<AppExit>,
) {
    if let Some(player) = input.video.as_mut() {
        let bg = &scene.cfg.background;
        let target = player
            .source
            .frame_at(head.sec, bg.video_playback_rate, bg.video_offset_sec);
        match player.poll(target, head.seek_serial) {
            Ok(Some(frame)) => {
                upload.pixels = Some(frame);
                upload.version += 1;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("MidiUnfolder: video playback failed: {e:#}");
                exit.write(AppExit::error());
            }
        }
    }
}

fn upload_video(
    upload: Option<Res<Upload>>,
    images: Res<RenderAssets<GpuImage>>,
    queue: Res<RenderQueue>,
    mut last: Local<u64>,
) {
    let Some(upload) = upload else { return };
    if upload.version == *last {
        return;
    }
    let (Some(data), Some(gpu)) = (&upload.pixels, images.get(&upload.texture)) else {
        return;
    };
    // Mutating a Bevy Image asset would allocate a fresh GPU texture during preparation.
    // Upload into the existing allocation, retaining the same texture view and bind group.
    queue.write_texture(
        gpu.texture.as_image_copy(),
        data,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(gpu.size.width * 4),
            rows_per_image: Some(gpu.size.height),
        },
        gpu.size,
    );
    *last = upload.version;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_plan_scales_pyramid_levels_and_bounds_kernel_taps() {
        let fine = BlurPlan::compute(1512, 1080, 1920.0, 1080.0, 4.0, Fit::Cover);
        assert!(fine.mip_sizes.is_empty());
        assert!(!fine.use_bspline);
        assert_eq!(fine.out_size, UVec2::new(1512, 1080));
        assert!(fine.half_radius.x > 0 && fine.half_radius.x <= 24);

        let med = BlurPlan::compute(1512, 1080, 1920.0, 1080.0, 12.0, Fit::Cover);
        assert_eq!(med.mip_sizes, vec![UVec2::new(756, 540)]);
        assert!(med.use_bspline);
        assert!(med.sigma_pass.x > 3.0 && med.half_radius.x <= 24);

        let wide = BlurPlan::compute(1512, 1080, 1920.0, 1080.0, 100.0, Fit::Cover);
        assert_eq!(
            wide.mip_sizes,
            vec![
                UVec2::new(756, 540),
                UVec2::new(378, 270),
                UVec2::new(189, 135),
                UVec2::new(95, 68),
            ]
        );
        assert_eq!(wide.out_size, UVec2::new(95, 68));
        assert!(wide.use_bspline);
        assert!(wide.sigma_pass.x > 4.0 && wide.sigma_pass.x < 6.0);
        assert!(wide.half_radius.x > 0 && wide.half_radius.x <= 24);

        let ultra = BlurPlan::compute(1512, 1080, 1920.0, 1080.0, 200.0, Fit::Cover);
        assert_eq!(ultra.mip_sizes.len(), 5);
        assert_eq!(ultra.out_size, UVec2::new(48, 34));
        assert!(ultra.half_radius.x <= MAX_HALF_RADIUS);

        // 4K source image at 200px blur reaches pyramid level 6 without kernel truncation
        let uhd = BlurPlan::compute(3840, 2160, 1920.0, 1080.0, 200.0, Fit::Cover);
        assert_eq!(uhd.mip_sizes.len(), 6);
        assert_eq!(uhd.out_size, UVec2::new(60, 34));
        assert!(uhd.sigma_pass.x > 4.0 && uhd.sigma_pass.x <= MAX_SIGMA_PER_LEVEL);
        assert!(uhd.half_radius.x <= MAX_HALF_RADIUS);

        // Window auto-fit (e.g. 1920x1080 -> 1650x928) keeps `out_size` immutable and sigma invariant
        for radius in [6.0, 12.0, 24.0, 60.0, 120.0, 200.0] {
            let init = BlurPlan::compute(1920, 1080, 1920.0, 1080.0, radius, Fit::Cover);
            let (resized_sigma, resized_r) = BlurPlan::sigma_for_fixed_pyramid(
                1920,
                1080,
                init.mip_sizes.len(),
                1650.0,
                928.125,
                radius,
                Fit::Cover,
            );
            assert!(
                (resized_sigma - init.sigma_pass).length() < 1e-4,
                "radius={radius}: init={:?}, resized={:?}",
                init.sigma_pass,
                resized_sigma
            );
            assert_eq!(resized_r, init.half_radius);
        }

        // Arbitrary aspect-ratio window drag keeps valid bounded kernel taps on the fixed pyramid
        let init_wide = BlurPlan::compute(1920, 1080, 1920.0, 1080.0, 80.0, Fit::Cover);
        let (tall_sigma, tall_r) = BlurPlan::sigma_for_fixed_pyramid(
            1920,
            1080,
            init_wide.mip_sizes.len(),
            720.0,
            1280.0,
            80.0,
            Fit::Cover,
        );
        assert!(tall_sigma.x > 0.0 && tall_sigma.y > 0.0);
        assert!(tall_r.x >= 1 && tall_r.x <= MAX_HALF_RADIUS);
        assert!(tall_r.y >= 1 && tall_r.y <= MAX_HALF_RADIUS);
    }
}
