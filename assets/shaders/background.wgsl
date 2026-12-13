#import bevy_sprite::mesh2d_vertex_output::VertexOutput

struct Background {
    solid: vec4<f32>,
    top: vec4<f32>,
    bottom: vec4<f32>,
    tint: vec4<f32>,
    view: vec4<f32>,      // viewport pixels, source aspect, mode
    fx: vec4<f32>,        // dim, vignette, blur in viewport pixels, fit
    direction: vec4<f32>, // gradient dir.xy, use_bspline (z), is_srgb_blurred (w)
};
@group(2) @binding(0) var<uniform> bg: Background;
@group(2) @binding(1) var picture: texture_2d<f32>;
@group(2) @binding(2) var picture_sampler: sampler;

fn sample_rgb(uv: vec2<f32>) -> vec3<f32> {
    let pixel = textureSampleLevel(picture, picture_sampler, clamp(uv, vec2(0.), vec2(1.)), 0.);
    return mix(bg.solid.rgb, pixel.rgb, pixel.a);
}

fn srgb_to_linear_ch(x: f32) -> f32 {
    let c = clamp(select(0.0, x, x == x), 0.0, 1.0);
    let lo = c / 12.92;
    let hi = pow(max((c + 0.055) / 1.055, 0.0001), 2.4);
    return select(hi, lo, c <= 0.04045);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_ch(rgb.x),
        srgb_to_linear_ch(rgb.y),
        srgb_to_linear_ch(rgb.z),
    );
}

// Fast 4-tap Cubic B-Spline reconstruction (Sigg & Hadwiger) for C2-smooth upsampling
// of downsampled Gaussian pyramid textures with zero grid kinks or Mach banding.
fn sample_bicubic_bspline(uv: vec2<f32>) -> vec3<f32> {
    let tex_size = max(vec2<f32>(textureDimensions(picture)), vec2<f32>(1.0));
    let tc = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * tex_size - 0.5;
    let f = fract(tc);
    let tc0 = tc - f;

    let f2 = f * f;
    let f3 = f2 * f;

    let w0 = (1.0 / 6.0) * (1.0 - 3.0 * f + 3.0 * f2 - f3);
    let w1 = (1.0 / 6.0) * (4.0 - 6.0 * f2 + 3.0 * f3);
    let w2 = (1.0 / 6.0) * (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3);
    let w3 = (1.0 / 6.0) * f3;

    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let h0 = (tc0 - 0.5 + w1 / max(g0, vec2<f32>(1e-5))) / tex_size;
    let h1 = (tc0 + 1.5 + w3 / max(g1, vec2<f32>(1e-5))) / tex_size;

    let half_texel = 0.5 / tex_size;
    let max_uv = max(vec2<f32>(1.0) - half_texel, half_texel);
    let uv00 = clamp(vec2<f32>(h0.x, h0.y), half_texel, max_uv);
    let uv10 = clamp(vec2<f32>(h1.x, h0.y), half_texel, max_uv);
    let uv01 = clamp(vec2<f32>(h0.x, h1.y), half_texel, max_uv);
    let uv11 = clamp(vec2<f32>(h1.x, h1.y), half_texel, max_uv);

    let t00 = textureSampleLevel(picture, picture_sampler, uv00, 0.0).rgb;
    let t10 = textureSampleLevel(picture, picture_sampler, uv10, 0.0).rgb;
    let t01 = textureSampleLevel(picture, picture_sampler, uv01, 0.0).rgb;
    let t11 = textureSampleLevel(picture, picture_sampler, uv11, 0.0).rgb;

    let c0 = mix(t10, t00, g0.x);
    let c1 = mix(t11, t01, g0.x);
    return mix(c1, c0, g0.y);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv = in.uv;
    var rgb = bg.solid.rgb;
    if bg.view.w > 0.5 && bg.view.w < 1.5 {
        let direction = bg.direction.xy;
        let t = clamp(0.5 + dot((uv-0.5)*bg.view.xy, direction) / max(dot(bg.view.xy,abs(direction)),1.), 0.,1.);
        rgb = mix(bg.top.rgb, bg.bottom.rgb, t);
    }
    if bg.view.w >= 1.5 {
        let ratio = (bg.view.x/bg.view.y) / bg.view.z;
        var scale = vec2(1.);
        if bg.fx.w < 0.5 { scale = min(vec2(ratio,1./ratio),vec2(1.)); }
        else if bg.fx.w < 1.5 { scale = max(vec2(ratio,1./ratio),vec2(1.)); }
        let p = (uv-0.5)*scale + 0.5;
        if all(p >= vec2(0.)) && all(p <= vec2(1.)) {
            if bg.direction.w > 0.5 {
                var srgb: vec3<f32>;
                if bg.direction.z > 0.5 {
                    srgb = sample_bicubic_bspline(p);
                } else {
                    let dims = vec2<f32>(textureDimensions(picture));
                    let half_texel = 0.5 / dims;
                    srgb = textureSampleLevel(picture, picture_sampler, clamp(p, half_texel, vec2<f32>(1.0) - half_texel), 0.0).rgb;
                }
                rgb = srgb_to_linear(srgb);
            } else {
                rgb = sample_rgb(p);
            }
        }
    }
    rgb *= 1. - bg.fx.x;
    let edge = smoothstep(0.28, 1.42, length((uv-0.5)*2.));
    rgb = mix(rgb, bg.tint.rgb * (1.-bg.fx.x), edge*bg.fx.y);
    if (bg.view.w > 0.5 && bg.view.w < 1.5) || (bg.view.w >= 1.5 && bg.fx.z > 0.) {
        let noise = fract(52.9829189 * fract(dot(in.position.xy, vec2(0.06711056,0.00583715))))-0.5;
        rgb += noise / 255. * (0.08 + 1.6 * sqrt(max(rgb,vec3(0.))));
    }
    return vec4(max(rgb,vec3(0.)),1.);
}
