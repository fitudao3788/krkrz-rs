@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;

struct Corner {
    @builtin(position) position: vec4f,
    @location(0) at: vec2f,
}

@vertex
fn place(@builtin(vertex_index) index: u32) -> Corner {
    let at = vec2f(f32(index & 1u), f32(index >> 1u));
    return Corner(vec4f(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0), at);
}

@fragment
fn paint(corner: Corner) -> @location(0) vec4f {
    return vec4f(textureSample(picture, smooth_sampler, corner.at).rgb, 1.0);
}

/// 画素の形を残したまま拡大する。
@fragment
fn magnify(corner: Corner) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(picture));
    return vec4f(textureLoad(picture, vec2i(min(corner.at * size, size - 1.0)), 0).rgb, 1.0);
}

/// 透明な部分のある画像を重ねる。
@fragment
fn overlay(corner: Corner) -> @location(0) vec4f {
    return textureSample(picture, smooth_sampler, corner.at);
}

// ここから下は、輪郭の向きに合わせて拡大する。AMD FidelityFX Super Resolution 1.0 の EASU の方式。
// Copyright (c) 2021 Advanced Micro Devices, Inc. (MIT License: docs/licenses/fsr.txt)

fn load(at: vec2i) -> vec3f {
    let last = vec2i(textureDimensions(picture)) - 1;
    return textureLoad(picture, clamp(at, vec2i(0), last), 0).rgb;
}

fn luma(color: vec3f) -> f32 {
    return color.g + (color.r + color.b) * 0.5;
}

/// 並んだ 3 画素の明るさから、傾きと、輪郭らしさを求める。
fn slope(before: f32, center: f32, after: f32) -> vec2f {
    let steepest = max(max(abs(after - center), abs(center - before)), 1e-5);
    let direction = after - before;
    let edge = saturate(abs(direction) / steepest);
    return vec2f(direction, edge * edge);
}

struct Edge {
    direction: vec2f,
    strength: f32,
}

/// `center` の上下左右から輪郭を調べ、`weight` の割合で加える。
fn add_edge(edge: ptr<function, Edge>, weight: f32, up: f32, left: f32, center: f32, right: f32, down: f32) {
    let across = slope(left, center, right);
    let along = slope(up, center, down);
    (*edge).direction += vec2f(across.x, along.x) * weight;
    (*edge).strength += (across.y + along.y) * weight;
}

struct Kernel {
    direction: vec2f,
    stretch: vec2f,
    lobe: f32,
    limit: f32,
}

fn add_color(sum: ptr<function, vec4f>, kernel: Kernel, offset: vec2f, color: vec3f) {
    let along = dot(offset, kernel.direction);
    let across = dot(offset, vec2f(-kernel.direction.y, kernel.direction.x));
    let place = vec2f(along, across) * kernel.stretch;
    let distance = min(dot(place, place), kernel.limit);
    var base = 0.4 * distance - 1.0;
    var window = kernel.lobe * distance - 1.0;
    base = 25.0 / 16.0 * base * base - 9.0 / 16.0;
    window *= window;
    *sum += vec4f(color, 1.0) * base * window;
}

@fragment
fn enlarge(corner: Corner) -> @location(0) vec4f {
    let place = corner.at * vec2f(textureDimensions(picture)) - 0.5;
    let origin = floor(place);
    let part = place - origin;
    let at = vec2i(origin);

    // 周りの 12 画素。
    //     b c
    //   e f g h
    //   i j k l
    //     n o
    let b = load(at + vec2i(0, -1));
    let c = load(at + vec2i(1, -1));
    let e = load(at + vec2i(-1, 0));
    let f = load(at);
    let g = load(at + vec2i(1, 0));
    let h = load(at + vec2i(2, 0));
    let i = load(at + vec2i(-1, 1));
    let j = load(at + vec2i(0, 1));
    let k = load(at + vec2i(1, 1));
    let l = load(at + vec2i(2, 1));
    let n = load(at + vec2i(0, 2));
    let o = load(at + vec2i(1, 2));
    let fl = luma(f);
    let gl = luma(g);
    let jl = luma(j);
    let kl = luma(k);

    var edge = Edge(vec2f(0.0), 0.0);
    let rest = 1.0 - part;
    add_edge(&edge, rest.x * rest.y, luma(b), luma(e), fl, gl, jl);
    add_edge(&edge, part.x * rest.y, luma(c), fl, gl, luma(h), kl);
    add_edge(&edge, rest.x * part.y, fl, luma(i), jl, kl, luma(n));
    add_edge(&edge, part.x * part.y, gl, jl, kl, luma(l), luma(o));

    let is_flat = dot(edge.direction, edge.direction) < 1.0 / 32768.0;
    let direction = select(normalize(edge.direction + vec2f(1e-9, 0.0)), vec2f(1.0, 0.0), is_flat);
    let strength = edge.strength * edge.strength * 0.25;
    let longest = 1.0 / max(abs(direction.x), abs(direction.y));
    let lobe = 0.5 - 0.29 * strength;
    let kernel = Kernel(
        direction,
        vec2f(1.0 + (longest - 1.0) * strength, 1.0 - 0.5 * strength),
        lobe,
        1.0 / lobe,
    );

    var sum = vec4f(0.0);
    add_color(&sum, kernel, vec2f(0.0, -1.0) - part, b);
    add_color(&sum, kernel, vec2f(1.0, -1.0) - part, c);
    add_color(&sum, kernel, vec2f(-1.0, 0.0) - part, e);
    add_color(&sum, kernel, vec2f(0.0, 0.0) - part, f);
    add_color(&sum, kernel, vec2f(1.0, 0.0) - part, g);
    add_color(&sum, kernel, vec2f(2.0, 0.0) - part, h);
    add_color(&sum, kernel, vec2f(-1.0, 1.0) - part, i);
    add_color(&sum, kernel, vec2f(0.0, 1.0) - part, j);
    add_color(&sum, kernel, vec2f(1.0, 1.0) - part, k);
    add_color(&sum, kernel, vec2f(2.0, 1.0) - part, l);
    add_color(&sum, kernel, vec2f(0.0, 2.0) - part, n);
    add_color(&sum, kernel, vec2f(1.0, 2.0) - part, o);

    // 輪郭の外側に、にじみを作らない。
    let darkest = min(min(f, g), min(j, k));
    let brightest = max(max(f, g), max(j, k));
    return vec4f(clamp(sum.rgb / sum.a, darkest, brightest), 1.0);
}
