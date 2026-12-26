//! 続けて塗る画素の色を、まとめて求める。

use std::ops::Range;

use super::{Run, Triangle};
use crate::{Bitmap, simd};

/// 画像の色に掛ける値。
#[derive(Clone, Copy)]
pub enum Tint {
    None,
    Uniform([f32; 4]),
    /// 場所によって違うので、画素ごとに求める。
    Varying,
}

/// 区画の画素ごとの、画像の中での位置と、色に掛ける値。区画ごとに使い回す。
#[derive(Default)]
pub struct Scratch {
    u: Vec<f32>,
    v: Vec<f32>,
    tints: [Vec<f32>; 4],
    colors: Vec<u32>,
}

impl Scratch {
    /// `size` 画素分の場所を用意する。
    pub fn prepare(&mut self, size: usize) {
        for values in [&mut self.u, &mut self.v].into_iter().chain(&mut self.tints) {
            if values.len() < size {
                values.resize(size, 0.0);
            }
        }
    }

    /// `y` の行の `span` の画素について、三角形の中での値を求める。`line` は行の先頭。
    pub(super) fn place(&mut self, triangle: &Triangle, tint: Tint, y: i32, line: usize, span: Run) {
        let center = y as f32 + 0.5;
        let fill = |values: &mut [f32], index: usize| {
            let start = triangle.origin[index] + center * triangle.vertical[index];
            let step = triangle.horizontal[index];
            for (x, value) in (span.start..).zip(&mut values[line + span.start..line + span.end]) {
                *value = start + (x as i32 as f32 + 0.5) * step;
            }
        };
        fill(&mut self.u, 0);
        fill(&mut self.v, 1);
        if let Tint::Varying = tint {
            self.tints
                .iter_mut()
                .zip(2..)
                .for_each(|(values, index)| fill(values, index));
        }
    }

    /// `range` の画素の色。
    pub fn colors(&mut self, texture: &Bitmap, tint: Tint, range: Range<usize>) -> &mut [u32] {
        if self.colors.len() < range.len() {
            self.colors.resize(range.len(), 0);
        }
        let colors = &mut self.colors[..range.len()];
        sample_all(texture, &self.u[range.clone()], &self.v[range.clone()], colors);
        match tint {
            Tint::None => {}
            Tint::Uniform(ratios) => tint_evenly(colors, ratios),
            Tint::Varying => tint_all(colors, self.tints.each_ref().map(|values| &values[range.clone()])),
        }
        colors
    }
}

fn sample_all(texture: &Bitmap, u: &[f32], v: &[f32], colors: &mut [u32]) {
    let done = simd::sample_points(texture, u, v, colors);
    for (index, color) in colors.iter_mut().enumerate().skip(done) {
        *color = sample(texture, u[index], v[index]);
    }
}

fn tint_evenly(colors: &mut [u32], ratios: [f32; 4]) {
    let done = simd::tint_evenly(colors, ratios);
    let rest = &mut colors[done..];
    rest.iter_mut().for_each(|color| *color = tint(*color, ratios));
}

fn tint_all(colors: &mut [u32], ratios: [&[f32]; 4]) {
    let done = simd::tint_all(colors, ratios);
    for (index, color) in colors.iter_mut().enumerate().skip(done) {
        *color = tint(*color, ratios.map(|values| values[index]));
    }
}

/// 周りの 4 画素から滑らかに求めた色。外側は端の色が続くものとする。
#[inline(always)]
pub fn sample(texture: &Bitmap, u: f32, v: f32) -> u32 {
    let (width, height) = (texture.width(), texture.height());
    let (u, v) = (
        (u * 256.0 - 127.5).floor() as i32,
        (v * 256.0 - 127.5).floor() as i32,
    );
    let (x, y) = ((u >> 8).clamp(0, width - 1), (v >> 8).clamp(0, height - 1));
    let (next_x, next_y) = (
        ((u >> 8) + 1).clamp(0, width - 1),
        ((v >> 8) + 1).clamp(0, height - 1),
    );
    let (u, v) = ((u & 0xff) as u32, (v & 0xff) as u32);
    let (upper, lower) = (texture.row(y), texture.row(next_y));
    let mix = |a: u32, b: u32, ratio: u32| {
        let even = ((a & 0xff_00ff) * (256 - ratio) + (b & 0xff_00ff) * ratio) >> 8 & 0xff_00ff;
        let odd = ((a >> 8 & 0xff_00ff) * (256 - ratio) + (b >> 8 & 0xff_00ff) * ratio) & 0xff00_ff00;
        even | odd
    };
    let above = mix(upper[x as usize], upper[next_x as usize], u);
    let below = mix(lower[x as usize], lower[next_x as usize], u);
    mix(above, below, v)
}

/// 赤、緑、青、不透明度に、それぞれの値を掛ける。
#[inline(always)]
pub fn tint(color: u32, [red, green, blue, alpha]: [f32; 4]) -> u32 {
    let channel =
        |shift: u32, ratio: f32| (((color >> shift & 0xff) as f32 * ratio + 0.5) as u32).min(255) << shift;
    channel(16, red) | channel(8, green) | channel(0, blue) | channel(24, alpha)
}
