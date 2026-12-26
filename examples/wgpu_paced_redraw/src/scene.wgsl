// Copyright 2026 the Frameclock Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// xy = viewport, z = sample time, w = zoom. Cursor in physical pixels.
struct Scene { view: vec4f, cursor: vec2f, layers: f32, padding: f32 }
@group(0) @binding(0) var<uniform> scene: Scene;

@vertex fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corners = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(corners[index], 0, 1);
}

@fragment fn fragment(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = scene.view.xy;
    let scale = min(size.x, size.y) * scene.view.w;
    let p = (pos.xy - size * 0.5) / scale;
    let r = length(p);
    let pixel = 1.0 / scale;
    var color = vec3f(0.006, 0.013, 0.033) + 0.026 * exp(-3.0 * r);
    for (var i = 0.0; i < scene.layers; i += 1.0) {
        let lane = (i + 0.5) / scene.layers;
        let radius = 0.08 + 0.36 * lane;
        let phase = scene.view.z * (2.2 - lane) + lane * 6.283;
        let center = radius * vec2f(cos(phase), sin(phase));
        let tint = mix(vec3f(1, 0.34, 0.08), vec3f(0.05, 0.82, 1), lane);
        let track = 1.0 - smoothstep(0.0, pixel * 1.6, abs(r - radius));
        let d = length(p - center);
        color += tint * (0.13 * track + 0.42 * exp(-65.0 * d)
            + 1.0 - smoothstep(0.012, 0.012 + pixel, d));
    }
    let ring = abs(length(pos.xy - scene.cursor) - 13.0);
    return vec4f(color + (1.0 - smoothstep(1.0, 2.0, ring)), 1.0);
}
