//! 切り替え効果を足すプラグイン。

use std::{cell::Cell, rc::Rc};

use krkrz_graphics::{
    Bitmap, Mask, Rect, load,
    transition::{
        Effect, Renderer, Transition,
        extended::{Dense, Mosaic, Ripple, RotateSwap, RotateZoom, Turn, Wave},
        nagano::{
            Blur, BlurFade, Book, Flutter, HoneyTurn, Morphing, Motion, MultiRipple, RgbFade, RippleShape,
            ScanLine, Scatter, Spin, SpinKind, ZoomFade, rule_from_hue,
        },
        scene::{Animated, Scene},
    },
};
use krkrz_tjs2::{Error, Result, Value, call_value};

use crate::{
    engine::engine,
    events::report,
    native::layer::{BuiltIn, Layer, Options},
};

type Made = Result<Box<dyn Renderer>>;

fn animated(options: &Options, scene: impl Scene + 'static) -> Made {
    Ok(Box::new(Animated {
        scene,
        alpha: options.alpha,
        duration: options.duration()?,
    }))
}

fn center(options: &Options) -> Result<(Option<i32>, Option<i32>)> {
    let read = |name: &str| {
        let value = options.get(name);
        if value.is_void() {
            Ok(None)
        } else {
            value.int().map(|value| Some(value as i32))
        }
    };
    Ok((read("centerx")?, read("centery")?))
}

/// `extrans.dll`
pub fn register_extended() {
    let providers: [(&str, BuiltIn); 7] = [
        ("wave", |options| {
            let dense = match options.int("wavetype", 0)? {
                1 => Dense::Start,
                2 => Dense::End,
                _ => Dense::Middle,
            };
            let backgrounds = [
                options.int("bgcolor1", 0)? as u32,
                options.int("bgcolor2", 0)? as u32,
            ];
            animated(
                options,
                Wave {
                    height: options.int("maxh", 50)? as i32,
                    frequency: options.real("maxomega", 0.2)?,
                    backgrounds,
                    dense,
                },
            )
        }),
        ("mosaic", |options| {
            animated(
                options,
                Mosaic {
                    largest: options.int("maxsize", 30)? as i32,
                },
            )
        }),
        ("turn", |options| {
            animated(
                options,
                Turn {
                    background: options.int("bgcolor", 0)? as u32,
                },
            )
        }),
        ("rotatezoom", |options| {
            let zoom = [options.real("factor", 1.0)?, 1.0];
            rotate_zoom(options, zoom, [0.0, 2.0, -2.0], false)
        }),
        ("rotatevanish", |options| {
            rotate_zoom(options, [1.0, 0.0], [2.0, 2.0, 2.0], true)
        }),
        ("rotateswap", |options| {
            animated(
                options,
                RotateSwap {
                    background: options.int("bgcolor", 0)? as u32,
                    twist: options.real("twist", 1.0)?,
                },
            )
        }),
        ("ripple", |options| {
            let scene = Ripple {
                center: center(options)?,
                width: options.int("rwidth", 128)?.max(1) as i32,
                roundness: options.real("roundness", 1.0)?,
                speed: options.real("speed", 6.0)?,
                drift: options.int("maxdrift", 24)?.clamp(0, 127) as i32,
            };
            animated(options, scene)
        }),
    ];
    add(&providers);
}

fn rotate_zoom(
    options: &Options,
    zoom: [f64; 2],
    [accel, twist, twist_accel]: [f64; 3],
    moves_before: bool,
) -> Made {
    let scene = RotateZoom {
        zoom,
        accel: options.real("accel", accel)?,
        twist: options.real("twist", twist)?,
        twist_accel: options.real("twistaccel", twist_accel)?,
        center: center(options)?,
        moves_before,
    };
    animated(options, scene)
}

fn add(providers: &[(&str, BuiltIn)]) {
    let engine = engine();
    providers
        .iter()
        .for_each(|(name, provider)| engine.transitions.add_provider(name, Rc::new(*provider)));
}

/// ルールに使う画像。ファイルの名前か、レイヤーで指定する。
fn rule(options: &Options) -> Result<Bitmap> {
    let rule = options.get("rule");
    if let Some(layer) = rule.as_object().and_then(|object| object.native::<Layer>()) {
        return layer
            .image()
            .ok_or_else(|| Error::message("rule のレイヤーに画像がありません"));
    }
    if rule.is_void() {
        return Err(Error::message("切り替え効果の rule が指定されていません"));
    }
    let bytes = engine().images.read(&rule.string()?.to_string())?;
    Ok(load::load(&bytes)?.bitmap)
}

/// `extNagano.dll`
pub fn register_nagano() {
    let providers: [(&str, BuiltIn); 12] = [
        ("3duniversal", |options| {
            let either =
                |long: &str, short: &str, default: f64| options.real(long, options.real(short, default)?);
            let bound = |name: &str| options.int(name, 0).map(|bound| bound.clamp(0, 127) as i32);
            let motions = [
                Motion {
                    speed: either("speed1", "s1", 0.0)?,
                    accel: either("accel1", "a1", 0.0)?,
                    bound: bound("bound1")?,
                },
                Motion {
                    speed: either("speed2", "s2", 0.0)?,
                    accel: either("accel2", "a2", 0.0)?,
                    bound: bound("bound2")?,
                },
            ];
            let mut rule = rule(options)?;
            let kind = options.get("type");
            if !kind.is_void() && kind.string()?.to_string() == "HSB" {
                let pixels = rule.pixels_mut().iter_mut();
                pixels.for_each(|pixel| *pixel = rule_from_hue(*pixel));
            }
            animated(options, Scatter { rule, motions })
        }),
        ("blurfade", |options| {
            let read = |index: u32| -> Result<(i32, i32)> {
                let both = options.int(&format!("blur{index}"), 0)?;
                let one = |axis: &str| {
                    options
                        .int(&format!("blur{index}{axis}"), both)
                        .map(|value| value as i32)
                };
                Ok((one("x")?, one("y")?))
            };
            let blur = match options.int("type", 0)? {
                1 => Blur::Linear,
                _ => Blur::Average,
            };
            let exponent = options.real("exponent", 1.0)?;
            animated(
                options,
                BlurFade {
                    blur,
                    exponent: if exponent > 0.0 { exponent } else { 1.0 },
                    widths: [read(1)?, read(2)?],
                },
            )
        }),
        ("scanline", |options| animated(options, ScanLine)),
        ("zoomfade", |options| {
            let percent =
                |name: &str, default: i64| options.int(name, default).map(|value| value as f64 / 100.0);
            animated(
                options,
                ZoomFade {
                    zooms: [percent("zoom1", 100)?, percent("zoom2", 200)?],
                },
            )
        }),
        ("rgbfade", |options| {
            let delay = |name: &str| options.int(name, 0).map(|value| value.clamp(0, 255) as i32);
            animated(
                options,
                RgbFade {
                    delays: [
                        delay("delayB")?,
                        delay("delayG")?,
                        delay("delayR")?,
                        delay("delayA")?,
                    ],
                },
            )
        }),
        ("spin", |options| {
            let kinds = [
                spin_kind(options.int("type1", 0)?),
                spin_kind(options.int("type2", 1)?),
            ];
            animated(options, Spin { kinds })
        }),
        ("flutter", |options| {
            animated(
                options,
                Flutter {
                    back: options.int("back", 0)? as u32,
                    alpha: options.int("alpha", 255)? as u32 & 0xff,
                    slip: options.int("slip", 8)? as i32,
                },
            )
        }),
        ("book", |options| {
            let is_forward = match options.int("dir", -1)? {
                1 => false,
                -1 => engine().platform.now().is_multiple_of(2),
                _ => true,
            };
            animated(options, Book { is_forward })
        }),
        ("imagewipe", |options| {
            let mut image = rule(options)?;
            if options.int("dir", 0)? == 0 {
                image
                    .pixels_mut()
                    .iter_mut()
                    .for_each(|pixel| *pixel ^= 0x00ff_ffff);
            }
            let levels = image.pixels().iter().map(|pixel| {
                let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
                ((blue * 19 + green * 183 + red * 54) >> 8) as u8
            });
            let rule = Mask::from_pixels(image.width(), image.height(), levels.collect());
            let effect = Effect::Universal { rule, vague: 0 };
            Ok(Box::new(Transition {
                effect,
                alpha: options.alpha,
                duration: options.duration()?,
            }))
        }),
        ("honeyturn", |options| {
            // `order` と `twist` は、原作の DLL も受け取るだけで使わない。
            let scene = HoneyTurn::new(options.int("size", 32)? as i32, options.size);
            animated(options, scene)
        }),
        ("morphing", |options| {
            let (before, after) = (
                triangles(&options.get("before"))?,
                triangles(&options.get("after"))?,
            );
            animated(
                options,
                Morphing {
                    triangles: before
                        .into_iter()
                        .zip(after)
                        .map(|(before, after)| [before, after])
                        .collect(),
                },
            )
        }),
        ("multiripple", multi_ripple),
    ];
    add(&providers);
}

fn multi_ripple(options: &Options) -> Made {
    let positive =
        |name: &str, default: i64| -> Result<i32> { Ok(options.int(name, default)?.clamp(1, 0xffff) as i32) };
    let roundness = options.real("roundness", 1.0)?;
    let shape = RippleShape {
        count: positive("count", 6)?.min(20) as usize,
        wave_count: positive("wavecount", 2)?,
        width: positive("rwidth", 16)?,
        drift: options.int("maxdrift", 48)? as i32,
        roundness: if roundness > 0.0 { roundness } else { 1.0 },
        last_delay: options.real("delaylast", 1.0)?,
    };
    // C の標準の `rand` と同じ計算。
    let mut state = engine().platform.now() as u32;
    let random = move || {
        state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
        (state >> 16 & 0x7fff) as i32
    };
    let duration = options.duration()?;
    Ok(Box::new(Rippling {
        ripple: Animated {
            scene: MultiRipple::new(&shape, options.size, duration, random),
            alpha: options.alpha,
            duration,
        },
        callback: options.get("callback"),
        started: Cell::new(0),
    }))
}

/// 波紋が広がり始めるたびに、スクリプトの関数を呼ぶ。
struct Rippling {
    ripple: Animated<MultiRipple>,
    callback: Value,
    started: Cell<usize>,
}

impl Renderer for Rippling {
    fn duration(&self) -> u64 {
        self.ripple.duration
    }

    fn is_finished(&self, elapsed: u64) -> bool {
        let started = self.ripple.scene.started(elapsed);
        if self.started.replace(started) < started && self.callback.as_object().is_some() {
            report(call_value(&self.callback, None, &[]), "multiripple");
        }
        self.ripple.is_finished(elapsed)
    }

    fn render(&self, before: &Bitmap, after: &Bitmap, area: Rect, elapsed: u64) -> Bitmap {
        self.ripple.render(before, after, area, elapsed)
    }
}

fn spin_kind(number: i64) -> SpinKind {
    let is_reversed = number % 2 != 0;
    match number {
        -1 => SpinKind::Still,
        4 | 5 => SpinKind::LeftDoor { is_reversed },
        6 | 7 => SpinKind::RightDoor { is_reversed },
        _ => SpinKind::Box { is_reversed },
    }
}

/// 6 個の数値ごとに、1 つの三角形になる。
fn triangles(value: &Value) -> Result<Vec<[(f64, f64); 3]>> {
    let Some(items) = value
        .as_object()
        .and_then(|object| object.items().map(|items| items.borrow().clone()))
    else {
        return Ok(Vec::new());
    };
    let numbers = items.iter().map(Value::real).collect::<Result<Vec<_>>>()?;
    Ok(numbers
        .as_chunks::<6>()
        .0
        .iter()
        .map(|points| {
            [
                (points[0], points[1]),
                (points[2], points[3]),
                (points[4], points[5]),
            ]
        })
        .collect())
}
