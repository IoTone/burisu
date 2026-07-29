// Reading the sky-view table. Prepended to every shader that needs sky light,
// so there is exactly one copy of the coordinate mapping — the table's
// producer (`atmosphere.wgsl`) and its consumers must agree exactly, and the
// failure mode of not agreeing is a sky that is subtly wrong everywhere with
// nothing obviously broken to point at.
//
// The texture is passed in rather than referenced by name because each shader
// binds it at a different index.

const SKYVIEW_PI: f32 = 3.14159265;
/// Model radiance → display. The model's unit is "sun irradiance = 1", in
/// which a clear zenith lands near 0.03.
const SKY_EXPOSURE: f32 = 9.0;

fn skyview_uv(dir: vec3<f32>, sun: vec3<f32>) -> vec2<f32> {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    var forward = sun - up * sun.y;
    if (length(forward) < 1e-4) {
        forward = vec3<f32>(1.0, 0.0, 0.0);
    }
    forward = normalize(forward);
    let side = cross(up, forward);
    let flat_d = dir - up * dir.y;
    var azimuth = 0.0;
    if (length(flat_d) > 1e-5) {
        let f = normalize(flat_d);
        azimuth = atan2(abs(dot(f, side)), dot(f, forward));
    }
    // Square-root warp about the horizon: that is where all the variation is,
    // and a linear axis spends most of its resolution on empty blue.
    let cos_view = clamp(dir.y, -1.0, 1.0);
    let s = sign(cos_view) * sqrt(abs(cos_view));
    return vec2<f32>(clamp(azimuth / SKYVIEW_PI, 0.0, 1.0), clamp(s * 0.5 + 0.5, 0.0, 1.0));
}

fn sample_skyview(tex: texture_2d<f32>, dir: vec3<f32>, sun: vec3<f32>) -> vec3<f32> {
    let uv = skyview_uv(dir, sun);
    let dim = vec2<f32>(textureDimensions(tex));
    let p = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * (dim - 1.0);
    let i = vec2<i32>(floor(p));
    let f = p - floor(p);
    let last = vec2<i32>(dim) - vec2<i32>(1);
    let a = clamp(i, vec2<i32>(0), last);
    let b = clamp(i + vec2<i32>(1), vec2<i32>(0), last);
    let t00 = textureLoad(tex, vec2<i32>(a.x, a.y), 0).rgb;
    let t10 = textureLoad(tex, vec2<i32>(b.x, a.y), 0).rgb;
    let t01 = textureLoad(tex, vec2<i32>(a.x, b.y), 0).rgb;
    let t11 = textureLoad(tex, vec2<i32>(b.x, b.y), 0).rgb;
    return mix(mix(t00, t10, f.x), mix(t01, t11, f.x), f.y);
}

/// Sky light arriving at a surface facing `n`.
///
/// One table read, in the direction the surface faces. It is not a cosine-
/// weighted integral over the hemisphere — that would want a second table —
/// but it carries the thing the hemisphere lerp it replaces could not: the sky
/// is *brighter towards the sun*, so a slope facing the sunset is lit warm and
/// the one behind it is lit blue, which is most of what makes late light look
/// like late light.
fn sky_light(tex: texture_2d<f32>, n: vec3<f32>, sun: vec3<f32>) -> vec3<f32> {
    // Tilted up: a surface sees the sky above its own plane, not the sliver
    // along it, and sampling exactly along the normal of a vertical wall reads
    // the horizon band, which is the brightest part of the sky.
    let d = normalize(n + vec3<f32>(0.0, 0.55, 0.0));
    return sample_skyview(tex, d, sun) * SKY_EXPOSURE;
}
