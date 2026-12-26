//! 起動時の指定のうち、メニューから変えるとすぐに効くもの。

use crate::{
    engine::Engine,
    platform::{Enlarging, WindowChange, Zoom},
};

const NAMES: [&str; 3] = ["-smoothzoom", "-contfreq", "-memusage"];
/// 中間の大きさで拡大するときの、`-mzpercent` を省いた割合。
const DEFAULT_PERCENT: f64 = 50.0;

pub fn apply_all(engine: &Engine) {
    NAMES.iter().for_each(|name| apply(engine, name));
}

/// 値を変えた指定を反映する。
pub fn apply(engine: &Engine, name: &str) {
    match name {
        "-smoothzoom" | "-fszoom" | "-mzpercent" | "-maximizezoom" => {
            let enlarging = enlarging(|name| engine.argument(name));
            engine.platform.change_window(WindowChange::Enlarging(enlarging));
        }
        "-contfreq" => {
            let limit = engine.argument(name).and_then(|value| value.parse().ok());
            let limit = limit.filter(|frequency: &f64| *frequency > 0.0);
            engine.events.limit_continuous(limit);
            engine.platform.limit_frame_rate(limit);
        }
        "-memusage" if engine.argument(name).as_deref() == Some("low") => engine.images.set_limit(0),
        _ => {}
    }
}

fn enlarging(argument: impl Fn(&str) -> Option<String>) -> Enlarging {
    let full_screen = match argument("-fszoom").as_deref() {
        Some("outer") => Zoom::Between(1.0),
        Some("no") => Zoom::Fixed(1.0),
        Some("middle") => {
            let percent = argument("-mzpercent").and_then(|value| value.parse().ok());
            match percent.unwrap_or(DEFAULT_PERCENT) {
                percent if percent < 0.0 => Zoom::Fixed(-percent / 100.0),
                percent => Zoom::Between(percent.min(100.0) / 100.0),
            }
        }
        _ => Zoom::default(),
    };
    let is_same = argument("-maximizezoom").as_deref() == Some("fszoom");
    Enlarging {
        is_smooth: argument("-smoothzoom").as_deref() != Some("no"),
        full_screen,
        maximized: if is_same { full_screen } else { Zoom::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_screen(arguments: &[(&str, &str)]) -> Zoom {
        let find = |name: &str| arguments.iter().find(|(known, _)| *known == name);
        enlarging(|name| find(name).map(|(_, value)| (*value).into())).full_screen
    }

    #[test]
    fn reads_zoom() {
        assert_eq!(full_screen(&[]), Zoom::Between(0.0));
        assert_eq!(full_screen(&[("-fszoom", "outer")]), Zoom::Between(1.0));
        let middle = |percent| full_screen(&[("-fszoom", "middle"), ("-mzpercent", percent)]);
        assert_eq!(middle("30"), Zoom::Between(0.3));
        assert_eq!(middle("-200"), Zoom::Fixed(2.0));
    }
}
