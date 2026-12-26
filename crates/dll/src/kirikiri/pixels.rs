//! 1 行分の画素を計算する、本体の関数。名前は「写し方」「混ぜ方」「変種」の組み合わせで決まる。

use krkrz_graphics::{
    Blend, Method,
    blend::{blend_row, mix_all},
    transition::{AlphaKind, cross_fade_row},
};
use krkrz_tjs2::Result;

use crate::runtime::{Arguments, HostFunction, Runtime, with};

const ALPHA: u32 = 0xff00_0000;

/// 転送元の画素の選び方。
#[derive(Clone, Copy)]
enum Gather {
    /// 前から順に。
    Straight,
    /// 横に伸び縮みさせる。
    Stretch,
    /// 斜めに読む。
    Slant,
    /// 横に伸び縮みさせ、上下左右の画素を混ぜる。
    SmoothStretch,
    /// 斜めに読み、上下左右の画素を混ぜる。
    SmoothSlant,
}

use Gather::{Slant, SmoothSlant, SmoothStretch, Straight, Stretch};

const GATHERS: [(Gather, &str); 5] = [
    (Straight, ""),
    (Stretch, "Stretch"),
    (Slant, "LinTrans"),
    (SmoothStretch, "InterpStretch"),
    (SmoothSlant, "InterpLinTrans"),
];

/// 転送先の不透明度の扱いを表す、名前の終わり。
const HELD: &str = "_HDA";

fn pixel(runtime: &mut Runtime, row: u32, x: i32) -> u32 {
    runtime.memory().long(row.wrapping_add_signed(x.wrapping_mul(4)))
}

fn read_row(address: u32, count: u32) -> Vec<u32> {
    with(|runtime| {
        let bytes = runtime.memory().slice(address, count * 4).unwrap_or_default();
        let pixels = bytes.as_chunks().0.iter().map(|pixel| u32::from_le_bytes(*pixel));
        let mut pixels: Vec<u32> = pixels.collect();
        pixels.resize(count as usize, 0);
        pixels
    })
}

fn write_row(address: u32, pixels: &[u32]) {
    let bytes: Vec<u8> = pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).collect();
    with(|runtime| runtime.memory().write_all(address, &bytes));
}

/// 0 以上の、画素の数。
fn count(arguments: &mut Arguments) -> u32 {
    arguments.int().max(0) as u32
}

/// 固定小数の位置の、小数部分 (0〜256)。
fn fraction(position: i32) -> u32 {
    let part = (position as u32 & 0xffff) >> 8;
    part + (part >> 7)
}

impl Gather {
    /// 関数の引数を読み、転送先のアドレスと、転送元の画素の並びを返す。
    fn read(self, a: &mut Arguments) -> (u32, Vec<u32>) {
        let dest = a.long();
        if matches!(self, Straight) {
            let source = a.long();
            return (dest, read_row(source, count(a)));
        }
        let count = count(a);
        let source = a.long();
        let pixels = match self {
            Straight => unreachable!("上で済ませている"),
            Stretch => {
                let (start, step) = (a.int(), a.int());
                with(|runtime| {
                    positions(start, step, count)
                        .map(|x| pixel(runtime, source, x >> 16))
                        .collect()
                })
            }
            SmoothStretch => {
                let (below, blend_y) = (a.long(), a.long());
                let (start, step) = (a.int(), a.int());
                let ratio = blend_y + (blend_y >> 7);
                with(|runtime| {
                    let mut across = |row: u32, x: i32| {
                        let pair = [0, 1].map(|next| pixel(runtime, row, (x >> 16) + next));
                        mix_all(pair[0], pair[1], (x as u32 & 0xffff) >> 8)
                    };
                    positions(start, step, count)
                        .map(|x| mix_all(across(source, x), across(below, x), ratio))
                        .collect()
                })
            }
            Slant | SmoothSlant => {
                let (x, y, step_x, step_y, pitch) = (a.int(), a.int(), a.int(), a.int(), a.int());
                let row = |y: i32| source.wrapping_add_signed((y >> 16).wrapping_mul(pitch));
                let places = positions(x, step_x, count).zip(positions(y, step_y, count));
                with(|runtime| match self {
                    Slant => places.map(|(x, y)| pixel(runtime, row(y), x >> 16)).collect(),
                    _ => places
                        .map(|(x, y)| {
                            let mut across = |row: u32| {
                                let pair = [0, 1].map(|next| pixel(runtime, row, (x >> 16) + next));
                                mix_all(pair[0], pair[1], fraction(x))
                            };
                            let (above, below) = (across(row(y)), across(row(y).wrapping_add_signed(pitch)));
                            mix_all(above, below, fraction(y))
                        })
                        .collect(),
                })
            }
        };
        (dest, pixels)
    }

    /// 転送元を表す引数の、C++ での型。
    fn types(self) -> &'static str {
        match self {
            Straight => "tjs_uint32 *,const tjs_uint32 *,tjs_int",
            Stretch => "tjs_uint32 *,tjs_int,const tjs_uint32 *,tjs_int,tjs_int",
            Slant | SmoothSlant => {
                "tjs_uint32 *,tjs_int,const tjs_uint32 *,tjs_int,tjs_int,tjs_int,tjs_int,tjs_int"
            }
            SmoothStretch => {
                "tjs_uint32 *,tjs_int,const tjs_uint32 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int"
            }
        }
    }

    fn register(self, runtime: &mut Runtime, name: &str, has_opacity: bool, blend: Blend) {
        let opacity = if has_opacity { ",tjs_int" } else { "" };
        let name = format!("void ::TVP{name}({}{opacity})", self.types());
        runtime.add_function(&name, move |a: &mut Arguments| {
            let (dest, source) = self.read(a);
            let opacity = if has_opacity { a.int().clamp(0, 255) } else { 255 };
            let blend = Blend { opacity, ..blend };
            if blend.is_plain_copy() {
                write_row(dest, &source);
            } else {
                let mut row = read_row(dest, source.len() as u32);
                blend_row(&mut row, &source, blend);
                write_row(dest, &row);
            }
            Ok(0)
        });
    }
}

/// 固定小数の位置を、`step` ずつ進める。
fn positions(start: i32, step: i32, count: u32) -> impl Iterator<Item = i32> {
    (0..count as i32).map(move |index| start.wrapping_add(step.wrapping_mul(index)))
}

/// 名前が `_HDA` の有無だけで分かれる混ぜ方。
const PLAIN_BLENDS: [(&str, Method); 21] = [
    ("AddBlend", Method::Add),
    ("SubBlend", Method::Subtract),
    ("MulBlend", Method::Multiply),
    ("ColorDodgeBlend", Method::Dodge),
    ("DarkenBlend", Method::Darken),
    ("LightenBlend", Method::Lighten),
    ("ScreenBlend", Method::Screen),
    ("PsAlphaBlend", Method::PsNormal),
    ("PsAddBlend", Method::PsAdditive),
    ("PsSubBlend", Method::PsSubtractive),
    ("PsMulBlend", Method::PsMultiplicative),
    ("PsScreenBlend", Method::PsScreen),
    ("PsOverlayBlend", Method::PsOverlay),
    ("PsHardLightBlend", Method::PsHardLight),
    ("PsSoftLightBlend", Method::PsSoftLight),
    ("PsColorDodgeBlend", Method::PsColorDodge),
    ("PsColorDodge5Blend", Method::PsColorDodge5),
    ("PsColorBurnBlend", Method::PsColorBurn),
    ("PsLightenBlend", Method::PsLighten),
    ("PsDarkenBlend", Method::PsDarken),
    ("PsExclusionBlend", Method::PsExclusion),
];

/// 不透明度を持つ転送先のための変種もある混ぜ方。
/// 名前の後ろに付く文字ごとの `Method` は、付けないもの、`_d`、`_a` の順。
const LAYER_BLENDS: [(&str, [Option<Method>; 3]); 2] = [
    (
        "AlphaBlend",
        [
            Some(Method::Alpha),
            Some(Method::AlphaOnAlpha),
            Some(Method::AlphaOnAddAlpha),
        ],
    ),
    (
        "AdditiveAlphaBlend",
        [Some(Method::AddAlpha), None, Some(Method::AddAlphaOnAddAlpha)],
    ),
];

/// いつも不透明度を受け取る混ぜ方。
const CONSTANT_BLENDS: [(&str, Method, bool); 4] = [
    ("ConstAlphaBlend", Method::Copy, false),
    ("ConstAlphaBlend_HDA", Method::Copy, true),
    ("ConstAlphaBlend_d", Method::CopyOnAlpha, false),
    ("ConstAlphaBlend_a", Method::CopyOnAddAlpha, false),
];

pub fn register(runtime: &mut Runtime) {
    for (gather, prefix) in GATHERS {
        let mut add = |name: &str, has_opacity: bool, method: Method, holds_alpha: bool| {
            let blend = Blend::new(method, 255, holds_alpha);
            gather.register(runtime, &format!("{prefix}{name}"), has_opacity, blend);
        };
        for (name, methods) in LAYER_BLENDS {
            for (method, kind) in methods.into_iter().zip(["", "d", "a"]) {
                let Some(method) = method else { continue };
                let separator = if kind.is_empty() { "" } else { "_" };
                add(&format!("{name}{separator}{kind}"), false, method, false);
                add(&format!("{name}_{kind}o"), true, method, false);
                if kind.is_empty() {
                    add(&format!("{name}{HELD}"), false, method, true);
                    add(&format!("{name}{HELD}_o"), true, method, true);
                }
            }
        }
        for (name, method, holds_alpha) in CONSTANT_BLENDS {
            add(name, true, method, holds_alpha);
        }
        if matches!(gather, Straight) {
            for (name, method) in PLAIN_BLENDS.into_iter().chain([
                ("PsDiffBlend", Method::PsDifference),
                ("PsDiff5Blend", Method::PsDifference5),
            ]) {
                add(name, false, method, false);
                add(&format!("{name}_o"), true, method, false);
                add(&format!("{name}{HELD}"), false, method, true);
                add(&format!("{name}{HELD}_o"), true, method, true);
            }
            add("CopyColor", false, Method::Copy, true);
        } else {
            add("Copy", false, Method::Copy, false);
            add("ColorCopy", false, Method::Copy, true);
        }
        // 転送先を、不透明にする。
        add("CopyOpaqueImage", false, Method::CopyOnAlpha, false);
    }
    for (name, kind) in [
        ("", AlphaKind::Opaque),
        ("_d", AlphaKind::Alpha),
        ("_a", AlphaKind::AddAlpha),
    ] {
        let name = format!(
            "void ::TVPConstAlphaBlend_SD{name}(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int,tjs_int)"
        );
        runtime.add_function(&name, move |a: &mut Arguments| {
            let (dest, first, second, count) = (a.long(), a.long(), a.long(), count(a));
            let mut row = read_row(first, count);
            cross_fade_row(
                &mut row,
                &read_row(second, count),
                kind,
                a.int().clamp(0, 255) as u32,
            );
            write_row(dest, &row);
            Ok(0)
        });
    }
}

/// 今ある画素を、1 つずつ置き換える。引数は、転送先、数、値 (あれば) の順。
fn replace(arguments: &mut Arguments, has_value: bool, change: impl Fn(u32, u32) -> u32) -> Result<u64> {
    let (dest, count) = (arguments.long(), count(arguments));
    let value = if has_value { arguments.long() } else { 0 };
    let mut row = read_row(dest, count);
    row.iter_mut().for_each(|pixel| *pixel = change(*pixel, value));
    write_row(dest, &row);
    Ok(0)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("void ::TVPFillARGB(tjs_uint32 *,tjs_int,tjs_uint32)", |a| {
        replace(a, true, |_, value| value)
    }),
    ("void ::TVPFillARGB_NC(tjs_uint32 *,tjs_int,tjs_uint32)", |a| {
        replace(a, true, |_, value| value)
    }),
    ("void ::TVPFillColor(tjs_uint32 *,tjs_int,tjs_uint32)", |a| {
        replace(a, true, |pixel, value| pixel & ALPHA | value & !ALPHA)
    }),
    ("void ::TVPFillMask(tjs_uint32 *,tjs_int,tjs_uint32)", |a| {
        replace(a, true, |pixel, value| pixel & !ALPHA | value << 24)
    }),
    (
        "void ::TVPCopyMask(tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        |a| {
            let (dest, source) = Straight.read(a);
            let row = read_row(dest, source.len() as u32);
            let mixed = row.iter().zip(&source);
            let mixed: Vec<u32> = mixed.map(|(old, new)| old & !ALPHA | new & ALPHA).collect();
            write_row(dest, &mixed);
            Ok(0)
        },
    ),
];
