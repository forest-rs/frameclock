// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> motion: vec4f;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var<uniform> graph: array<vec4f, 32>;

const pi = 3.14159265;
const mint = vec3f(0.13, 0.94, 0.81);
const warm = vec3f(1.0, 0.37, 0.12);
const iris = vec3f(0.42, 0.34, 1.0);

fn rotate(p: vec2f, angle: f32) -> vec2f {
    let v = vec2f(cos(angle), sin(angle));
    return vec2f(dot(p, vec2f(v.x, -v.y)), dot(p, v.yx));
}

fn hash(p: vec2f) -> f32 {
    var a = fract(p.xyx * vec3f(0.1031, 0.1030, 0.0973));
    a += dot(a, a.yzx + 33.33);
    return fract((a.x + a.y) * a.z);
}

fn stars(p: vec2f, scale: f32) -> f32 {
    let cell = floor(p / scale);
    let id = hash(cell);
    let offset = vec2f(id, hash(cell + 43.0)) * 0.8 + 0.1;
    let d = length((fract(p / scale) - offset) * scale);
    return smoothstep(0.55, 1.0, id) * exp(-d*d * 1.7) * id;
}

fn glow(d: f32, radius: f32) -> f32 {
    return exp(-abs(d) / radius);
}

@fragment
fn fragment(v: VertexOutput) -> @location(0) vec4f {
    let p = v.world_position.xy;
    let t = motion.x;
    let q = p - vec2f(0.0, 22.0);
    let r = length(q);
    var color = vec3f(0.002, 0.004, 0.013);
    color += vec3f(0.012, 0.030, 0.070) * glow(r, 320.0);
    color += vec3f(0.45, 0.68, 1.0) * (0.35 * stars(p, 29.0) + 0.1 * stars(p, 13.0));
    let sky = rotate(q, 0.42);
    color += iris * 0.036 * glow(sky.y + 18.0 * sin(sky.x * 0.02), 62.0) * glow(r, 410.0);

    // A fine radial scale gives the eye a fixed reference during motion.
    let theta = atan2(q.y, q.x);
    let tick = abs(fract(theta * 90.0 / pi + 0.5) - 0.5);
    let major = abs(fract(theta * 6.0 / pi + 0.5) - 0.5) < 0.02;
    color += mint * select(0.08, 0.4, major) * (1.0 - smoothstep(0.015, 0.095, tick))
        * (1.0 - smoothstep(1.0, 2.0, abs(r - 242.0) - select(0.0, 4.0, major)));

    let sky_color = color;
    // Back-to-front luminous orbits with long tapered trails.
    for (var i = 0; i < 7; i += 1) {
        let n = f32(i);
        let radius = 100.0 + 40.0 * n;
        let angle = 0.03 + (n - 3.0) * 0.13 + 0.09 * sin(t * 0.26 + n) + motion.y;
        let tilt = 0.45 + 0.12 * sin(n * 2.1 + t * 0.19) + motion.z;
        let a = rotate(q, angle);
        let b = vec2f(a.x, a.y / tilt);
        let d = abs(length(b) - radius) * mix(tilt, 1.0, abs(b.x) / max(1.0, length(b)));
        let phase = t * (2.9 - n * 0.36) + n * 2.39996;
        let ball = radius * vec2f(cos(phase), sin(phase) * tilt);
        let dist = length(a - ball);
        let size = 4.2 + 1.1 * n;
        let hue = select(select(mint, iris, i % 3 == 1), warm, i % 3 == 2);
        let tail = fract((phase - atan2(b.y, b.x)) / (2.0 * pi));
        let weight = exp(-tail * 9.0);
        color += hue * ((0.17 + 1.3 * weight) * glow(d, 0.6 + weight)
            + 0.30 * weight * glow(d, 7.0));
        color += hue * (0.68 * glow(dist, size * 1.6) + 0.12 * glow(dist, 36.0));
        let lit = clamp(0.6 - dot(a - ball, normalize(ball)) / size, 0.0, 1.0);
        color = mix(color, hue * (0.16 + 1.2 * lit) + pow(lit, 6.0) * 0.6,
            1.0 - smoothstep(size - 0.6, size + 0.6, dist));
    }

    // An eclipsed core with rippling bands and a bright solar limb.
    let sun = 55.0;
    let normal = vec3f(q / sun, sqrt(max(0.0, 1.0 - r*r/(sun*sun))));
    let light = clamp(dot(normal, normalize(vec3f(-0.76, 0.5, -0.25))), 0.0, 1.0);
    let band = 0.5 + 0.5 * cos(normal.y * 67.0 + sin(normal.x * 6.0 + t) + normal.z * 7.0);
    let rim = pow(min(1.0, r / sun), 12.0);
    let surface = vec3f(0.006, 0.011, 0.032) + iris * 0.06 * band
        + (0.18 + 0.82 * light) * rim * mint + vec3f(0.34, 0.71, 1.0) * light * light;
    color += mix(iris, mint, 0.5 + 0.5 * sin(theta - t * 0.6)) * glow(r - sun, 16.0);
    color = mix(color, surface, 1.0 - smoothstep(sun - 0.5, sun + 0.5, r));
    color += vec3f(0.62, 0.94, 1.0) * glow(r - sun, 0.9);

    color = mix(color, sky_color, smoothstep(235.0, 270.0, abs(q.y)));

    // One column per update. A common 50 ms scale keeps modes comparable.
    let chart = p - vec2f(-514.0, -288.0);
    if (chart.x >= 0.0 && chart.x < 1024.0 && chart.y >= 0.0 && chart.y < 42.0) {
        let slot = u32(chart.x / 8.0);
        let ms = graph[slot / 4u][slot % 4u];
        let bar = select(mint, warm, ms > 25.0);
        color += mint * 0.065 * glow(chart.y - 14.0, 0.5);
        if (fract(chart.x / 8.0) < 0.74 && chart.y < ms * 0.84) {
            color += bar * (0.28 + 0.55 * smoothstep(ms * 0.84 - 2.0, ms * 0.84, chart.y));
        }
    }
    return vec4f(color, 1.0);
}
