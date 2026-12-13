struct BlurUniform {
    solid: vec4<f32>,
    sigma_texel: vec2<f32>,
    direction: vec2<i32>,
    half_radius: vec2<i32>,
    flags: vec2<u32>, // x: 1 if src is linear Rgba8UnormSrgb (composited & converted to sRGB), 0 if already perceptual sRGB
};

@group(0) @binding(0) var<uniform> params: BlurUniform;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var src_sampler: sampler;
@group(0) @binding(3) var dst_tex: texture_storage_2d<rgba16float, write>;

fn sanitize_ch(x: f32) -> f32 {
    return clamp(select(0.0, x, x == x), 0.0, 1.0);
}

fn linear_to_srgb_ch(x: f32) -> f32 {
    let c = sanitize_ch(x);
    let lo = 12.92 * c;
    let hi = 1.055 * pow(max(c, 0.0031308), 1.0 / 2.4) - 0.055;
    return select(hi, lo, c <= 0.0031308);
}

fn linear_to_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_ch(rgb.x),
        linear_to_srgb_ch(rgb.y),
        linear_to_srgb_ch(rgb.z),
    );
}

fn fetch_srgb(uv: vec2<f32>, src_dims: vec2<f32>) -> vec3<f32> {
    let safe_dims = max(src_dims, vec2<f32>(1.0));
    let half_texel = 0.5 / safe_dims;
    let clamped_uv = clamp(uv, half_texel, max(vec2<f32>(1.0) - half_texel, half_texel));
    let sample = textureSampleLevel(src_tex, src_sampler, clamped_uv, 0.0);
    if params.flags.x != 0u {
        let a = sanitize_ch(sample.a);
        let composited = mix(params.solid.rgb, sample.rgb, a);
        return linear_to_srgb(composited);
    }
    return clamp(
        select(vec3<f32>(0.0), sample.rgb, sample.rgb == sample.rgb),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

// 13-tap Jimenez anti-aliased downsample operating in perceptual sRGB space so highlights
// stay lush without washing dark regions out into bright pastel fog.
@compute @workgroup_size(8, 8, 1)
fn downsample(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_tex);
    if gid.x >= dst_dims.x || gid.y >= dst_dims.y {
        return;
    }
    let src_dims = vec2<f32>(textureDimensions(src_tex));
    let ts = 1.0 / src_dims;
    let uv = (vec2<f32>(gid.xy) + 0.5) / vec2<f32>(dst_dims);

    let a = fetch_srgb(uv + vec2<f32>(-2.0, -2.0) * ts, src_dims);
    let b = fetch_srgb(uv + vec2<f32>( 0.0, -2.0) * ts, src_dims);
    let c = fetch_srgb(uv + vec2<f32>( 2.0, -2.0) * ts, src_dims);
    let j = fetch_srgb(uv + vec2<f32>(-1.0, -1.0) * ts, src_dims);
    let k = fetch_srgb(uv + vec2<f32>( 1.0, -1.0) * ts, src_dims);
    let d = fetch_srgb(uv + vec2<f32>(-2.0,  0.0) * ts, src_dims);
    let e = fetch_srgb(uv, src_dims);
    let f = fetch_srgb(uv + vec2<f32>( 2.0,  0.0) * ts, src_dims);
    let l = fetch_srgb(uv + vec2<f32>(-1.0,  1.0) * ts, src_dims);
    let m = fetch_srgb(uv + vec2<f32>( 1.0,  1.0) * ts, src_dims);
    let g = fetch_srgb(uv + vec2<f32>(-2.0,  2.0) * ts, src_dims);
    let h = fetch_srgb(uv + vec2<f32>( 0.0,  2.0) * ts, src_dims);
    let i = fetch_srgb(uv + vec2<f32>( 2.0,  2.0) * ts, src_dims);

    let out = e * 0.125
        + (a + c + g + i) * 0.03125
        + (b + d + f + h) * 0.0625
        + (j + k + l + m) * 0.125;

    textureStore(dst_tex, vec2<i32>(gid.xy), vec4<f32>(out, 1.0));
}

// Separable 1D Gaussian pass (Horizontal or Vertical via `params.direction`).
@compute @workgroup_size(8, 8, 1)
fn gaussian_1d(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_tex);
    if gid.x >= dst_dims.x || gid.y >= dst_dims.y {
        return;
    }
    let src_dims = vec2<f32>(textureDimensions(src_tex));
    let step_uv = vec2<f32>(params.direction) / src_dims;
    let uv = (vec2<f32>(gid.xy) + 0.5) / vec2<f32>(dst_dims);

    let r = select(params.half_radius.y, params.half_radius.x, params.direction.x != 0);
    let sigma = select(params.sigma_texel.y, params.sigma_texel.x, params.direction.x != 0);

    if r <= 0 || sigma <= 0.01 {
        let c = fetch_srgb(uv, src_dims);
        textureStore(dst_tex, vec2<i32>(gid.xy), vec4<f32>(c, 1.0));
        return;
    }

    var acc = fetch_srgb(uv, src_dims);
    var w_sum = 1.0;
    let inv_two_sigma2 = 0.5 / (sigma * sigma);

    for (var k: i32 = 1; k <= r; k++) {
        let fk = f32(k);
        let w = exp(-fk * fk * inv_two_sigma2);
        let off = fk * step_uv;
        acc += (fetch_srgb(uv + off, src_dims) + fetch_srgb(uv - off, src_dims)) * w;
        w_sum += 2.0 * w;
    }

    textureStore(dst_tex, vec2<i32>(gid.xy), vec4<f32>(acc / w_sum, 1.0));
}
