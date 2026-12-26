use super::*;
use crate::psd::{Descriptor, Item, Key};

const RED: u32 = 0xffff_0000;
const GREEN: u32 = 0xff00_ff00;
const BLUE: u32 = 0xff00_00ff;

fn add(psd: &mut Psd, area: Rect, color: u32, blend: &[u8; 4]) -> usize {
    let image = Bitmap::new(area.width(), area.height(), color);
    psd.add_layer("", (area.left, area.top), &image, *blend, 255, None)
        .unwrap()
}

fn square(from: i32, to: i32) -> Rect {
    Rect::new(from, from, to - from, to - from)
}

fn document(side: i32) -> Psd {
    Psd::blank(side, side).unwrap()
}

fn draw(psd: &Psd) -> Bitmap {
    let options = Options::default();
    let (image, _) = psd.composite(&options, None).unwrap();
    // 使い回しても、同じ結果になる。
    let mut cache = Cache::default();
    for _ in 0..2 {
        assert!(psd.composite(&options, Some(&mut cache)).unwrap().0.pixels() == image.pixels());
    }
    image
}

fn choice(name: &str) -> Item {
    Item::Choice(Key::new("kind"), Key::new(name))
}

fn color([red, green, blue]: [u8; 3]) -> Item {
    let parts = [("Rd  ", red), ("Grn ", green), ("Bl  ", blue)];
    let parts = parts.map(|(name, value)| (name, Item::Real(value.into())));
    Item::Descriptor(false, Descriptor::with("RGBC", parts.into()))
}

fn set_effect(psd: &mut Psd, index: usize, name: &str, mut items: Vec<(&str, Item)>) {
    items.extend([("Md  ", choice("Nrml")), ("Opct", Item::Integer(100))]);
    let effect = Item::Descriptor(false, Descriptor::with(name, items));
    let layer = psd.edit(index).unwrap();
    layer.set_block(b"lfx2", vec![0, 0, 0, 0, 0, 0, 0, 16]);
    layer.set_descriptor(b"lfx2", 8, &Descriptor::with("null", vec![(name, effect)]));
}

/// `range` のレイヤーをフォルダーに入れて、その番号を返す。
fn enclose(psd: &mut Psd, range: std::ops::Range<usize>, blend: &[u8; 4]) -> usize {
    let folder = add(psd, Rect::default(), 0, blend);
    let end = add(psd, Rect::default(), 0, b"norm");
    psd.edit(folder).unwrap().kind = LayerKind::Folder;
    psd.edit(end).unwrap().kind = LayerKind::Hidden;
    psd.move_layer(end, range.start);
    psd.move_layer(folder + 1, range.end + 1);
    range.end + 1
}

#[test]
fn blends_layers() {
    let expected = [
        (b"norm", 0x4080c0),
        (b"mul ", 0x323226),
        (b"scrn", 0xd6b2cc),
        (b"diff", 0x881c8e),
        (b"dark", 0x406432),
        (b"lite", 0xc880c0),
    ];
    for (blend, color) in expected {
        let mut psd = document(2);
        add(&mut psd, square(0, 2), 0xffc8_6432, b"norm");
        add(&mut psd, square(0, 2), 0xff40_80c0, blend);
        assert_eq!(
            draw(&psd).pixels(),
            [0xff00_0000 | color; 4],
            "{}",
            blend.escape_ascii()
        );
    }
    let mut psd = document(2);
    let layer = add(&mut psd, square(1, 2), RED, b"norm");
    psd.edit(layer).unwrap().opacity = 128;
    assert_eq!(draw(&psd).pixels(), [0, 0, 0, 0x80ff_0000]);
}

#[test]
fn clips_to_the_layer_below() {
    let mut psd = document(4);
    add(&mut psd, square(0, 4), BLUE, b"norm");
    add(&mut psd, square(1, 3), RED, b"norm");
    let clipped = add(&mut psd, square(2, 4), GREEN, b"norm");
    psd.edit(clipped).unwrap().is_clipped = true;
    let image = draw(&psd);
    assert_eq!(
        [0, 1, 2, 3].map(|place| image.get(place, place).unwrap()),
        [BLUE, RED, GREEN, BLUE]
    );
    let options = Options::default();
    let mut cache = Cache::default();
    let mut at = |x, y| psd.layer_at((x, y), &options, &mut cache, 1);
    assert_eq!(
        [at(0, 0), at(1, 1), at(2, 2), at(3, 3), at(4, 0)],
        [Some(0), Some(1), Some(2), Some(0), None]
    );
}

#[test]
fn separates_folders() {
    // 乗算は、通過でないフォルダーの中では、フォルダーの外に効かない。
    let with = |blend: &[u8; 4], opacity: u8| {
        let mut psd = document(1);
        add(&mut psd, square(0, 1), RED, b"norm");
        add(&mut psd, square(0, 1), 0xff80_8080, b"mul ");
        let folder = enclose(&mut psd, 1..2, blend);
        assert_eq!((psd.layers[2].parent, folder), (Some(3), 3));
        psd.edit(folder).unwrap().opacity = opacity;
        draw(&psd).pixels()[0]
    };
    assert_eq!(with(b"norm", 255), 0xff80_8080);
    assert_eq!(with(b"pass", 255), 0xff80_0000);
    assert_eq!(with(b"pass", 0), RED);
}

#[test]
fn knocks_out_the_layers_below() {
    let mut psd = document(2);
    add(&mut psd, square(0, 2), RED, b"norm");
    let hole = add(&mut psd, square(0, 1), GREEN, b"norm");
    let layer = psd.edit(hole).unwrap();
    layer.set_block(b"knko", vec![1, 0, 0, 0]);
    layer.set_fill_opacity(0);
    psd.has_merged_alpha = true;
    assert_eq!(draw(&psd).pixels(), [0, RED, RED, RED]);
}

#[test]
fn adjusts_colors() {
    let mut psd = document(2);
    add(&mut psd, square(0, 1), RED, b"norm");
    let layer = add(&mut psd, Rect::default(), 0, b"norm");
    let layer = psd.edit(layer).unwrap();
    layer.kind = LayerKind::Adjust;
    layer.set_block(b"nvrt", Vec::new());
    assert_eq!(draw(&psd).pixels(), [0xff00_ffff, 0, 0, 0]);
    let options = Options {
        is_draft: true,
        ..Options::default()
    };
    let (image, stats) = psd.composite(&options, None).unwrap();
    assert_eq!((image.pixels()[0], stats.draft_skipped), (RED, 1));
}

#[test]
fn draws_strokes_and_shadows() {
    let mut psd = document(40);
    let layer = add(&mut psd, square(10, 30), RED, b"norm");
    let stroke = vec![
        ("Styl", choice("OutF")),
        ("PntT", choice("SClr")),
        ("Sz  ", Item::Integer(3)),
        ("Clr ", color([0, 0, 255])),
    ];
    set_effect(&mut psd, layer, "FrFX", stroke);
    let image = draw(&psd);
    let at = |x| image.get(x, 20).unwrap();
    assert_eq!([at(6), at(7), at(8), at(20)], [0, BLUE, BLUE, RED]);
    let (part, place) = psd.render_layer(layer, &Options::default()).unwrap();
    assert!(place.0 < 7 && place.1 < 7 && part.width() > 26);
    assert_eq!(part.get(8 - place.0, 20 - place.1), Some(BLUE));
    let plain = Options {
        plain: [layer].into(),
        ..Options::default()
    };
    assert_eq!(psd.render_layer(layer, &plain).unwrap().1, (10, 10));

    let shadow = vec![
        ("Clr ", color([0; 3])),
        ("uglg", Item::Bool(false)),
        ("lagl", Item::Integer(90)),
        ("Dstn", Item::Integer(6)),
        ("Ckmt", Item::Integer(100)),
        ("blur", Item::Integer(0)),
    ];
    set_effect(&mut psd, layer, "DrSh", shadow);
    let image = draw(&psd);
    // 光が上にあるので、影は下に出る。
    assert_eq!(
        [5, 34, 37].map(|y| image.get(20, y).unwrap()),
        [0, 0xff00_0000, 0]
    );
}

#[test]
fn draws_overlays_without_the_fill() {
    let mut psd = document(20);
    let layer = add(&mut psd, square(5, 15), RED, b"norm");
    set_effect(&mut psd, layer, "SoFi", vec![("Clr ", color([0, 255, 0]))]);
    psd.edit(layer).unwrap().set_fill_opacity(0);
    assert_eq!(draw(&psd).get(10, 10), Some(GREEN));
}

#[test]
fn keeps_every_effect_inside_its_area() {
    // 大きさの合わない計算があれば、ここで止まる。
    for name in ["OrGl", "IrGl", "IrSh", "ChFX", "ebbl", "GrFl"] {
        let mut psd = document(30);
        let layer = add(&mut psd, square(8, 22), RED, b"norm");
        let stop = |place: i32, value: [u8; 3]| {
            let items = vec![
                ("Clr ", color(value)),
                ("Lctn", Item::Integer(place)),
                ("Mdpn", Item::Integer(50)),
            ];
            Item::Descriptor(false, Descriptor::with("Clrt", items))
        };
        let stops = Item::List(vec![stop(0, [0; 3]), stop(4096, [255; 3])]);
        let mut items = vec![("blur", Item::Integer(6)), ("Clr ", color([0, 0, 255]))];
        if name == "GrFl" {
            let gradient = Descriptor::with("Grdn", vec![("Clrs", stops)]);
            items.push(("Grad", Item::Descriptor(false, gradient)));
        }
        set_effect(&mut psd, layer, name, items);
        let image = draw(&psd);
        assert_eq!(image.get(0, 0), Some(0), "{name}");
        assert!(
            image.pixels().iter().any(|pixel| !matches!(*pixel, 0 | RED)),
            "{name}"
        );
    }
}

#[test]
fn draws_gradients_from_end_to_end() {
    use gradient::{Gradient, GradientFill, Stop, Style};
    let stop = |location: f64| Stop {
        location,
        midpoint: 0.5,
        values: [location; 3],
    };
    let fill = GradientFill {
        gradient: Gradient::classic(vec![stop(1.0), stop(0.0)], 0.0),
        style: Style::Linear,
        angle: 0.0,
        scale: 1.0,
        is_reversed: false,
        is_aligned: true,
        offset: (0.0, 0.0),
    };
    let image = fill.draw(Rect::new(0, 0, 100, 2), [0.0, 0.0, 100.0, 2.0]);
    let red = |x: i32| image.get(x, 1).unwrap() >> 16 & 0xff;
    assert!(red(0) < 4 && red(99) > 250 && (126..130).contains(&red(50)));
}
