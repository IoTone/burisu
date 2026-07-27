// A physically based sky: Rayleigh, Mie and ozone, integrated through a real
// atmosphere, resolved into small lookup tables.
//
// **Why this and not the analytic sky it replaces.** A horizon-to-zenith
// gradient is two colours a person chose. It cannot know that the sky is blue
// because air scatters short wavelengths sixteen times more than long ones,
// that a sunset is red because the light has come through fifty times more air
// than at noon, or that twilight is *blue* rather than grey because ozone
// absorbs in the middle of the spectrum where nothing else does. Those are not
// stylistic choices; they are the reasons the sky looks the way it does, and a
// model that contains them gets every hour of the day right for free while a
// gradient gets each one right only if somebody tuned it.
//
// **Why LUTs.** The scattering integral is a ray march per view direction, and
// doing it per fragment at every frame is the expensive way. Following the
// shape Sébastien Hillaire published in 2020 — the technique, not the code —
// the work is factored into small tables that only change when the atmosphere
// or the sun does:
//
//   * a **transmittance** table, 256×64, over (altitude, view-zenith): how much
//     of a ray survives to the top of the atmosphere. Built once.
//   * a **multiple-scattering** table, 32×32, over (altitude, sun-zenith): the
//     light that arrives after bouncing more than once. This is the term that
//     makes the sky bright away from the sun and the one single-scattering
//     models are missing — without it a clear sky is far too dark near the
//     horizon and twilight collapses to black.
//   * a **sky-view** table, 192×108, over (azimuth-from-sun, view-zenith),
//     rebuilt when the sun moves. The dome and the ambient both read this.
//
// **Layout rules (V3D / Pi 5).** These are render passes to small textures
// rather than compute, so the four-storage-buffer limit never comes up; all
// parameters ride in a `rgba32float` table read with `textureLoad`, and every
// table lookup is a manual bilinear from `textureLoad` — no samplers.

// ---- Earth, in kilometres ------------------------------------------------

const GROUND_R: f32 = 6360.0;
const TOP_R: f32 = 6460.0;

// Rayleigh scattering at sea level, per km, per channel. The 1/λ⁴ dependence
// is already in these three numbers — that ratio, roughly 1 : 2.3 : 5.7, *is*
// why the sky is blue.
const RAYLEIGH: vec3<f32> = vec3<f32>(0.005802, 0.013558, 0.033100);
/// Scale height: the atmosphere thins by 1/e every 8 km.
const RAYLEIGH_H: f32 = 8.0;

// Mie — aerosols, dust, haze. Nearly wavelength-independent, which is why haze
// is white, and strongly forward-scattering, which is why the sky is bright
// around the sun.
const MIE_SCATTER: f32 = 0.003996;
const MIE_ABSORB: f32 = 0.000444;
const MIE_H: f32 = 1.2;
/// Asymmetry of the Mie phase function. 0.8 is a standard clear-air aerosol.
const MIE_G: f32 = 0.8;

// Ozone absorbs and does not scatter, in a layer centred at 25 km. It is the
// reason a clear twilight is deep blue instead of grey: by then the sunlight
// reaching the observer has taken a long path through the ozone layer, which
// removes the middle of the spectrum and leaves the ends.
const OZONE: vec3<f32> = vec3<f32>(0.000650, 0.001881, 0.000085);
const OZONE_CENTRE: f32 = 25.0;
const OZONE_WIDTH: f32 = 15.0;

const PI: f32 = 3.14159265;

// Parameters table (Renderer::write_atmosphere):
//   0: sun direction xyz, w = sun disc irradiance
//   1: x = aerosol multiplier (haze), y = ozone multiplier,
//      z = ground albedo, w = exposure
@group(0) @binding(0) var params: texture_2d<f32>;
// Bound for the passes that need them; a pass that does not use a table binds
// the transmittance table twice rather than growing the layout.
@group(0) @binding(1) var transmittance_lut: texture_2d<f32>;
@group(0) @binding(2) var multiscatter_lut: texture_2d<f32>;

fn sun_dir() -> vec3<f32> {
    return normalize(textureLoad(params, vec2<i32>(0, 0), 0).xyz);
}
fn haze() -> f32 {
    return textureLoad(params, vec2<i32>(1, 0), 0).x;
}
fn ozone_amount() -> f32 {
    return textureLoad(params, vec2<i32>(1, 0), 0).y;
}
fn ground_albedo() -> f32 {
    return textureLoad(params, vec2<i32>(1, 0), 0).z;
}

/// Scattering and extinction at an altitude, in km above sea level.
struct Medium {
    rayleigh: vec3<f32>,
    mie: f32,
    extinction: vec3<f32>,
};

fn medium_at(altitude: f32) -> Medium {
    let h = max(altitude, 0.0);
    let rayleigh_d = exp(-h / RAYLEIGH_H);
    let mie_d = exp(-h / MIE_H) * haze();
    // A tent, not a Gaussian: cheaper, and the difference is invisible.
    let ozone_d = max(0.0, 1.0 - abs(h - OZONE_CENTRE) / OZONE_WIDTH) * ozone_amount();

    var m: Medium;
    m.rayleigh = RAYLEIGH * rayleigh_d;
    m.mie = MIE_SCATTER * mie_d;
    m.extinction = m.rayleigh + vec3<f32>(m.mie + MIE_ABSORB * mie_d) + OZONE * ozone_d;
    return m;
}

/// Distance from a point to the top of the atmosphere along a direction, or to
/// the ground if the ray hits it first. `r` is the distance from the planet
/// centre, `mu` the cosine between the ray and straight up.
fn ray_length(r: f32, mu: f32) -> f32 {
    // Ground intersection: the discriminant of |p + t·d| = GROUND_R.
    let ground_disc = r * r * (mu * mu - 1.0) + GROUND_R * GROUND_R;
    if (ground_disc >= 0.0 && mu < 0.0) {
        return max(-r * mu - sqrt(ground_disc), 0.0);
    }
    let top_disc = r * r * (mu * mu - 1.0) + TOP_R * TOP_R;
    return max(-r * mu + sqrt(max(top_disc, 0.0)), 0.0);
}

// ---- transmittance table --------------------------------------------------
//
// u ← view zenith cosine, v ← altitude. Both linear: the table is smooth in
// both and a clever parameterisation would buy nothing here.

fn transmittance_uv(r: f32, mu: f32) -> vec2<f32> {
    return vec2<f32>(
        clamp(mu * 0.5 + 0.5, 0.0, 1.0),
        clamp((r - GROUND_R) / (TOP_R - GROUND_R), 0.0, 1.0),
    );
}

/// Manual bilinear — no samplers anywhere in this engine.
fn sample_lut(tex: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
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

fn transmittance(r: f32, mu: f32) -> vec3<f32> {
    return sample_lut(transmittance_lut, transmittance_uv(r, mu));
}

struct FsIn {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

/// Full-screen triangle. Three vertices, no buffers.
@vertex
fn lut_vs(@builtin(vertex_index) vi: u32) -> FsIn {
    var out: FsIn;
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    out.uv = vec2<f32>(x, y);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

@fragment
fn transmittance_fs(in: FsIn) -> @location(0) vec4<f32> {
    let mu = in.uv.x * 2.0 - 1.0;
    let r = GROUND_R + in.uv.y * (TOP_R - GROUND_R);
    let len = ray_length(r, mu);

    // 40 steps is enough because the integrand is a smooth exponential; the
    // half-step offset makes it a midpoint rule rather than a left sum, which
    // matters near the horizon where the path is long.
    const STEPS: i32 = 40;
    var depth = vec3<f32>(0.0);
    let dt = len / f32(STEPS);
    for (var i = 0; i < STEPS; i++) {
        let t = (f32(i) + 0.5) * dt;
        let ri = sqrt(max(r * r + t * t + 2.0 * r * t * mu, GROUND_R * GROUND_R));
        depth += medium_at(ri - GROUND_R).extinction * dt;
    }
    return vec4<f32>(exp(-depth), 1.0);
}

// ---- phase functions ------------------------------------------------------

fn rayleigh_phase(cos_t: f32) -> f32 {
    return 3.0 / (16.0 * PI) * (1.0 + cos_t * cos_t);
}

/// Cornette-Shanks: Henyey-Greenstein corrected to keep the Rayleigh-like
/// symmetry at small g, which is a better fit to Mie than plain HG.
fn mie_phase(cos_t: f32) -> f32 {
    let g = MIE_G;
    let k = 3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g);
    return k * (1.0 + cos_t * cos_t) / pow(max(1.0 + g * g - 2.0 * g * cos_t, 1e-4), 1.5);
}

// ---- multiple scattering table --------------------------------------------
//
// Light that has bounced more than once. Single scattering alone leaves a
// clear sky far too dark away from the sun and turns twilight black; this is
// the term that fills it in. The approximation — treat higher orders as
// isotropic and sum the geometric series of a single bounce factor — is
// Hillaire's, and it is accurate enough that the error is invisible against
// a full multiple-scattering solution.

const MS_SAMPLES: i32 = 8;
const MS_STEPS: i32 = 20;

@fragment
fn multiscatter_fs(in: FsIn) -> @location(0) vec4<f32> {
    let sun_cos = in.uv.x * 2.0 - 1.0;
    let r = GROUND_R + in.uv.y * (TOP_R - GROUND_R);
    let sun = vec3<f32>(0.0, sun_cos, sqrt(max(1.0 - sun_cos * sun_cos, 0.0)));
    let origin = vec3<f32>(0.0, r, 0.0);

    // Integrate over directions on the sphere with a cheap uniform spiral.
    var luminance = vec3<f32>(0.0);
    var multiplier = vec3<f32>(0.0);
    let inv = 1.0 / f32(MS_SAMPLES * MS_SAMPLES);
    for (var i = 0; i < MS_SAMPLES; i++) {
        for (var j = 0; j < MS_SAMPLES; j++) {
            let theta = PI * (f32(i) + 0.5) / f32(MS_SAMPLES);
            let phi = 2.0 * PI * (f32(j) + 0.5) / f32(MS_SAMPLES);
            let dir = vec3<f32>(
                sin(theta) * cos(phi),
                cos(theta),
                sin(theta) * sin(phi),
            );
            let len = ray_length(r, dir.y);
            let dt = len / f32(MS_STEPS);
            var throughput = vec3<f32>(1.0);
            var l = vec3<f32>(0.0);
            var f_ms = vec3<f32>(0.0);
            for (var k = 0; k < MS_STEPS; k++) {
                let t = (f32(k) + 0.5) * dt;
                let p = origin + dir * t;
                let ri = max(length(p), GROUND_R);
                let m = medium_at(ri - GROUND_R);
                let step_t = exp(-m.extinction * dt);
                let scatter = m.rayleigh + vec3<f32>(m.mie);
                // Isotropic: this term is what higher orders look like once
                // they have lost their directionality, which they do quickly.
                let sun_mu = dot(normalize(p), sun);
                let sun_t = transmittance(ri, sun_mu);
                let integrand = scatter * (1.0 / (4.0 * PI));
                l += throughput * integrand * sun_t * dt;
                f_ms += throughput * integrand * dt;
                throughput *= step_t;
            }
            luminance += l * inv;
            multiplier += f_ms * inv;
        }
    }
    // Σ fᵐ = 1/(1−f): every further bounce, in closed form.
    let ms = luminance / max(vec3<f32>(1.0) - multiplier, vec3<f32>(1e-4));
    return vec4<f32>(ms, 1.0);
}

// ---- sky-view table -------------------------------------------------------
//
// u ← azimuth away from the sun, 0 at the sun's meridian and 1 opposite; the
// sky is symmetric about that plane so half of it is all there is.
// v ← view zenith, square-root-warped about the horizon, because that is where
// all the interesting variation lives and a linear axis spends most of its
// resolution on empty blue.

const SKY_STEPS: i32 = 32;
/// The observer's altitude. The whole map is a couple of kilometres across, so
/// treating the camera as standing at a fixed low altitude is exact enough and
/// keeps the table two-dimensional.
const OBSERVER_H: f32 = 0.4;

fn skyview_dir(uv: vec2<f32>, sun: vec3<f32>) -> vec3<f32> {
    let azimuth = uv.x * PI;
    // Undo the sqrt warp.
    let s = uv.y * 2.0 - 1.0;
    let cos_view = sign(s) * s * s;
    let sin_view = sqrt(max(1.0 - cos_view * cos_view, 0.0));

    // Build a frame whose x axis points along the sun's horizontal bearing.
    let up = vec3<f32>(0.0, 1.0, 0.0);
    var forward = sun - up * sun.y;
    if (length(forward) < 1e-4) {
        forward = vec3<f32>(1.0, 0.0, 0.0);
    }
    forward = normalize(forward);
    let side = cross(up, forward);
    return forward * (sin_view * cos(azimuth)) + side * (sin_view * sin(azimuth)) + up * cos_view;
}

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
    let cos_view = clamp(dir.y, -1.0, 1.0);
    let s = sign(cos_view) * sqrt(abs(cos_view));
    return vec2<f32>(clamp(azimuth / PI, 0.0, 1.0), clamp(s * 0.5 + 0.5, 0.0, 1.0));
}

@fragment
fn skyview_fs(in: FsIn) -> @location(0) vec4<f32> {
    let sun = sun_dir();
    let dir = skyview_dir(in.uv, sun);
    let r = GROUND_R + OBSERVER_H;
    let origin = vec3<f32>(0.0, r, 0.0);
    let len = ray_length(r, dir.y);
    if (len <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let cos_t = dot(dir, sun);
    let rp = rayleigh_phase(cos_t);
    let mp = mie_phase(cos_t);

    var throughput = vec3<f32>(1.0);
    var radiance = vec3<f32>(0.0);
    // Quadratic step distribution: fine near the observer, where the medium is
    // dense and changing fastest.
    var prev = 0.0;
    for (var i = 0; i < SKY_STEPS; i++) {
        let f1 = f32(i + 1) / f32(SKY_STEPS);
        let t1 = len * f1 * f1;
        let dt = t1 - prev;
        let t = prev + dt * 0.5;
        prev = t1;

        let p = origin + dir * t;
        let ri = max(length(p), GROUND_R);
        let m = medium_at(ri - GROUND_R);
        let up_p = normalize(p);
        let sun_mu = dot(up_p, sun);

        // Shadowed by the planet? Below the horizon at this point there is no
        // direct sunlight, only what has already bounced.
        let ground_disc = ri * ri * (sun_mu * sun_mu - 1.0) + GROUND_R * GROUND_R;
        let lit = select(1.0, 0.0, ground_disc >= 0.0 && sun_mu < 0.0);

        let sun_t = transmittance(ri, sun_mu) * lit;
        let single = m.rayleigh * rp + vec3<f32>(m.mie * mp);
        let multi = sample_lut(multiscatter_lut, vec2<f32>(sun_mu * 0.5 + 0.5,
            clamp((ri - GROUND_R) / (TOP_R - GROUND_R), 0.0, 1.0)))
            * (m.rayleigh + vec3<f32>(m.mie));

        // Analytic integration of the in-scattering over the step, which is
        // exact for constant coefficients and much better than a midpoint sum
        // when the step is optically thick.
        let step_t = exp(-m.extinction * dt);
        let inscatter = (single * sun_t + multi)
            * (vec3<f32>(1.0) - step_t)
            / max(m.extinction, vec3<f32>(1e-9));
        radiance += throughput * inscatter;
        throughput *= step_t;
    }
    return vec4<f32>(radiance, 1.0);
}
