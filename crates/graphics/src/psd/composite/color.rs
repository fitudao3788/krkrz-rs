//! 付加情報に書かれた色。

use super::gradient::{from_linear, multiply};
use crate::psd::Descriptor;

/// 赤、緑、青。`info` がなければ黒。
pub fn read_color(info: Option<&Descriptor>) -> [u8; 3] {
    let Some(info) = info else {
        return [0; 3];
    };
    let number = |name| info.number(name).unwrap_or(0.0);
    let part = |name| number(name) / 100.0;
    let color = match &info.class.name[..] {
        b"HSBC" => from_hue(number("H   ") / 60.0, part("Strt"), part("Brgh")).map(|value| value * 255.0),
        b"Grsc" => [(1.0 - part("Gry ")) * 255.0; 3],
        b"CMYC" => ["Cyn ", "Mgnt", "Ylw "].map(|name| (1.0 - part(name)) * (1.0 - part("Blck")) * 255.0),
        _ if info.get("redFloat").is_some() => {
            ["redFloat", "greenFloat", "blueFloat"].map(|name| number(name) * 255.0)
        }
        _ => ["Rd  ", "Grn ", "Bl  "].map(number),
    };
    color.map(|value| (value + 0.5) as u8)
}

/// `hue` は、一周を 6 とする。
fn from_hue(hue: f64, saturation: f64, brightness: f64) -> [f64; 3] {
    let hue = hue.rem_euclid(6.0);
    let along = hue.fract();
    let low = brightness * (1.0 - saturation);
    let falling = brightness * (1.0 - saturation * along);
    let rising = brightness * (1.0 - saturation * (1.0 - along));
    match hue as u8 {
        0 => [brightness, rising, low],
        1 => [falling, brightness, low],
        2 => [low, brightness, rising],
        3 => [low, falling, brightness],
        4 => [rising, low, brightness],
        _ => [brightness, low, falling],
    }
}

/// Lab (D50) から sRGB へ。
pub fn from_lab([lightness, a, b]: [f64; 3]) -> [u8; 3] {
    const TO_RGB: [[f64; 3]; 3] = [
        [3.133_856_1, -1.616_866_7, -0.490_614_6],
        [-0.978_768_4, 1.916_141_5, 0.033_454],
        [0.071_945_3, -0.228_991_4, 1.405_242_7],
    ];
    const EDGE: f64 = 6.0 / 29.0;
    let y = (lightness + 16.0) / 116.0;
    let [x, y, z] = [y + a / 500.0, y, y - b / 200.0].map(|root| {
        if root > EDGE {
            root.powi(3)
        } else {
            3.0 * EDGE * EDGE * (root - 4.0 / 29.0)
        }
    });
    let light = multiply(&TO_RGB, [0.9642 * x, y, 0.8249 * z]);
    light.map(|value| (from_linear(value) * 255.0 + 0.5) as u8)
}
