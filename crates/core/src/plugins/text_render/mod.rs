//! `textrender.dll`。文章を組み、1 文字ずつの位置と表示時刻を求める `TextRenderBase` クラス。

mod layout;
mod ruby;
mod style;

use std::{cell::RefCell, rc::Rc};

use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Str, Value};

use self::{
    layout::{Character, Context, Layout, Request},
    ruby::Ruby,
    style::Style,
};

#[derive(Default)]
struct TextRender {
    layout: RefCell<Layout>,
}

impl Native for TextRender {}

fn this(call: &Call) -> Result<Rc<TextRender>> {
    call.native()
}

fn change_style(call: &Call, change: impl FnOnce(&mut Layout) -> Result<()>) -> Result<Value> {
    change(&mut this(call)?.layout.borrow_mut())?;
    Ok(Value::Void)
}

/// スクリプトのイベント関数に問い合わせる。
struct Events<'a> {
    object: &'a Object,
    native: Rc<TextRender>,
}

impl Events<'_> {
    fn ask(&self, name: &str, args: &[Value]) -> Result<Value> {
        self.object.call(name, args)
    }
}

impl Context for Events<'_> {
    fn font_changed(&self, style: &mut Style) -> Result<()> {
        self.native.layout.borrow_mut().style = style.clone();
        let font = Object::dictionary();
        font.define("face", style.face.clone().into());
        font.define("bold", style.bold.into());
        font.define("italic", style.italic.into());
        self.ask("onFontChange", &[font.into()])?;
        *style = self.native.layout.borrow().style.clone();
        Ok(())
    }

    fn text_length(&self, text: &Str, size: f64, is_vertical: bool) -> Result<f64> {
        if is_vertical {
            return Ok(size);
        }
        self.ask("onGetTextWidth", &[text.clone().into(), size.into()])?
            .real()
    }

    fn graph_size(&self, name: &Str) -> Result<(f64, f64)> {
        let size = self.ask("onGetGraphSize", &[name.clone().into()])?;
        let size = size.object()?;
        Ok((size.get("width")?.real()?, size.get("height")?.real()?))
    }

    fn evaluate(&self, expression: &Str) -> Result<Str> {
        self.ask("onEval", &[expression.clone().into()])?.string()
    }

    fn label_time(&self, name: &Str) -> Result<f64> {
        self.ask("onLabel", &[name.clone().into()])?.real()
    }
}

fn render(call: &Call) -> Result<Value> {
    call.require(1)?;
    let native = this(call)?;
    let events = Events {
        object: call.this()?,
        native: native.clone(),
    };
    // 問い合わせの途中でスクリプトが装飾を読めるように、組む間は取り出しておく。
    let mut layout = native.layout.take();
    native.layout.borrow_mut().default = layout.default.clone();
    let text = call.arg(0).string()?;
    let request = Request {
        auto_indent: call.get_or(1, 0)?,
        interval: call.get_or(2, 0.0)?,
        total: call.get_or(3, 0.0)?,
    };
    let fits = layout.render(&text, request, &events);
    events.native.layout.replace(layout);
    fits.map(Value::from)
}

fn dictionary<const N: usize>(members: [(&str, Value); N]) -> Object {
    let result = Object::dictionary();
    for (name, value) in members {
        result.define(name, value);
    }
    result
}

fn describe(layout: &Layout, character: &Character) -> Value {
    let style = &character.style;
    let is_vertical = layout.options.is_vertical;
    let (x, y) = layout.position(character);
    let result = dictionary([
        ("text", character.text.clone().into()),
        ("graph", character.is_graph.into()),
        ("x", x.into()),
        ("y", y.into()),
        ("cw", character.length.into()),
        ("size", character.size.into()),
        ("face", style.face.clone().into()),
        ("bold", style.bold.into()),
        ("italic", style.italic.into()),
        ("color", style.color.into()),
        ("shadow", style.shadow.into()),
        ("shadowColor", style.shadow_color.into()),
        ("shadowDiff", style.shadow_distance.into()),
        ("edge", style.edge.into()),
        ("edgeColor", style.edge_color.into()),
        ("vertical", is_vertical.into()),
        ("delay", character.time.into()),
        ("link", character.link.map_or(-1, |link| link as i32).into()),
    ]);
    if let Some(link) = character.link {
        result.define("linkName", layout.links[link].clone().into());
    }
    if !character.rubies.is_empty() {
        let describe = |ruby: &Ruby| {
            let (x, y) = if is_vertical {
                (ruby.height, ruby.along)
            } else {
                (ruby.along, -ruby.height)
            };
            dictionary([
                ("text", ruby.text.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("size", ruby.size.into()),
            ])
            .into()
        };
        let rubies = character.rubies.iter().map(describe).collect();
        result.define("ruby", Object::array(rubies).into());
    }
    result.into()
}

fn characters(call: &Call) -> Result<Value> {
    let this = this(call)?;
    let layout = this.layout.borrow();
    let start = call.get_or::<i32>(0, 0)?.max(0) as usize;
    let count = match call.get_or::<i32>(1, 0)? {
        ..=0 => usize::MAX,
        count => count as usize,
    };
    let shown = layout.characters.iter().skip(start).take(count);
    let described = shown.map(|character| describe(&layout, character)).collect();
    Ok(Object::array(described).into())
}

fn key_waits(call: &Call) -> Result<Value> {
    let this = this(call)?;
    let layout = this.layout.borrow();
    let describe = |wait: &layout::KeyWait| {
        dictionary([("pos", wait.position.into()), ("time", wait.time.into())]).into()
    };
    Ok(Object::array(layout.key_waits.iter().map(describe).collect()).into())
}

fn set_options(call: &Call) -> Result<Value> {
    let source = call.arg(0).object()?;
    let this = this(call)?;
    let mut layout = this.layout.borrow_mut();
    let options = &mut layout.options;
    let value = |name: &str| source.slot(&name.into()).filter(|value| !value.is_void());
    for (name, target) in [
        ("following", &mut options.following),
        ("leading", &mut options.leading),
        ("begin", &mut options.begin),
        ("end", &mut options.end),
    ] {
        if let Some(value) = value(name) {
            *target = value.string()?;
        }
    }
    if let Some(value) = value("kinsoku_max") {
        options.hanging = value.int()?.max(0) as usize;
    }
    let ignored = &mut options.ignored;
    for (name, target) in [
        ("ignore_color", &mut ignored.color),
        ("ignore_size", &mut ignored.size),
        ("ignore_delay", &mut ignored.delay),
        ("ignore_over", &mut ignored.over),
        ("ignore_overx", &mut ignored.over_x),
        ("ignore_overy", &mut ignored.over_y),
        ("ignore_ruby", &mut ignored.ruby),
        ("ignore_type", &mut ignored.emphasis),
        ("ignore_face", &mut ignored.face),
        ("ignore_style", &mut ignored.arrangement),
    ] {
        if let Some(value) = value(name) {
            *target = value.truthy();
        }
    }
    if let Some(value) = value("width_time_scale") {
        options.scales_time = value.int()? != 0;
    }
    for (name, target) in [
        ("word_break", &mut options.breaks_words),
        ("vertical", &mut options.is_vertical),
    ] {
        if let Some(value) = value(name) {
            *target = value.truthy();
        }
    }
    Ok(Value::Void)
}

/// 左、上、右、下。
type Area = (f64, f64, f64, f64);

fn area(layout: &Layout, character: &Character) -> Area {
    let (x, y) = layout.position(character);
    if layout.options.is_vertical {
        (x - character.thickness, y, x, y + character.length)
    } else {
        (x, y, x + character.length, y + character.thickness)
    }
}

fn union(a: Area, b: Area) -> Area {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

fn is_inside(area: Area, x: f64, y: f64) -> bool {
    (area.0..area.2).contains(&x) && (area.1..area.3).contains(&y)
}

fn link_areas(layout: &Layout, link: usize) -> Vec<Area> {
    let merge = |line: Vec<&Character>| {
        let areas = line.into_iter().map(|character| area(layout, character));
        areas.reduce(union)
    };
    layout.link_lines(link).into_iter().filter_map(merge).collect()
}

/// リンクを、番号か名前で選ぶ。同じ名前のリンクがあれば、最初のものにする。
fn chosen_link(layout: &Layout, choice: &Value) -> Result<Option<usize>> {
    Ok(match choice {
        Value::String(name) => layout.links.iter().position(|link| link == name),
        number => usize::try_from(number.int()?).ok(),
    })
}

fn chosen_areas(call: &Call) -> Result<Vec<Area>> {
    let this = this(call)?;
    let layout = this.layout.borrow();
    let link = chosen_link(&layout, call.arg(0))?;
    Ok(link.map_or_else(Vec::new, |link| link_areas(&layout, link)))
}

fn link_at(layout: &Layout, x: f64, y: f64) -> Option<usize> {
    (0..layout.links.len()).find(|link| {
        let areas = link_areas(layout, *link);
        areas.into_iter().any(|area| is_inside(area, x, y))
    })
}

fn link_characters(call: &Call) -> Result<Value> {
    let this = this(call)?;
    let layout = this.layout.borrow();
    let characters = match chosen_link(&layout, call.arg(0))? {
        Some(link) => layout.link_lines(link).concat(),
        None => Vec::new(),
    };
    let described = characters
        .into_iter()
        .map(|character| describe(&layout, character));
    Ok(Object::array(described.collect()).into())
}

fn describe_area(area: Area) -> Value {
    dictionary([
        ("left", area.0.into()),
        ("top", area.1.into()),
        ("width", (area.2 - area.0).into()),
        ("height", (area.3 - area.1).into()),
    ])
    .into()
}

fn edge(call: &Call, side: usize) -> Result<Value> {
    Ok(this(call)?.layout.borrow().bounds()[side].into())
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("TextRenderBase", |object| {
        object.attach(Rc::new(TextRender::default()))
    })
    .constructor(|_| Ok(Value::Void))
    .method("render", render)
    .method("done", |call| {
        this(call)?.layout.borrow_mut().finish();
        Ok(Value::Void)
    })
    .method("newline", |call| {
        change_style(call, |layout| {
            layout.break_line();
            Ok(())
        })
    })
    .method("clear", |call| {
        change_style(call, |layout| ok_after!(layout.clear()))
    })
    .method("setRenderSize", |call| {
        let size = (call.get(0)?, call.get(1)?);
        change_style(call, |layout| {
            layout.size = size;
            Ok(())
        })
    })
    .method("setOption", set_options)
    .method("setDefault", |call| {
        change_style(call, |layout| layout.default.assign(call.arg(0).object()?))
    })
    .method("setFont", |call| {
        let native = this(call)?;
        native.layout.borrow_mut().style.assign(call.arg(0).object()?)?;
        let mut style = native.layout.borrow().style.clone();
        Events {
            object: call.this()?,
            native,
        }
        .font_changed(&mut style)?;
        Ok(Value::Void)
    })
    .method("setStyle", |call| {
        change_style(call, |layout| layout.style.assign(call.arg(0).object()?))
    })
    .method("resetFont", |call| {
        change_style(call, |layout| ok_after!(layout.reset_font()))
    })
    .method("resetStyle", |call| {
        change_style(call, |layout| {
            layout.style = layout.default.clone();
            Ok(())
        })
    })
    .method("getCharacters", characters)
    .method("getKeyWait", key_waits)
    .method("calcShowCount", |call| {
        Ok(this(call)?.layout.borrow().shown_count(call.get(0)?).into())
    })
    .method("calcLineOffset", |call| {
        Ok(this(call)?.layout.borrow().line_offset(call.get(0)?).into())
    })
    .method("contains", |call| {
        let [left, top, right, bottom] = this(call)?.layout.borrow().bounds();
        let is_contained = is_inside((left, top, right, bottom), call.get(0)?, call.get(1)?);
        Ok(is_contained.into())
    })
    .method("getLinkRects", |call| {
        let areas = chosen_areas(call)?.into_iter().map(describe_area);
        Ok(Object::array(areas.collect()).into())
    })
    .method("getLinkCharacters", link_characters)
    .method("getLinkNames", |call| {
        let names = this(call)?.layout.borrow().links.clone();
        Ok(Object::array(names.into_iter().map(Value::from).collect()).into())
    })
    .method("isLinkContains", |call| {
        let (x, y) = (call.get(1)?, call.get(2)?);
        let mut areas = chosen_areas(call)?.into_iter();
        Ok(areas.any(|area| is_inside(area, x, y)).into())
    })
    .method("getLinkOfPosition", |call| {
        let link = link_at(&this(call)?.layout.borrow(), call.get(0)?, call.get(1)?);
        Ok(link.map_or(-1, |link| link as i32).into())
    })
    .property(
        "fontScale",
        |call| Ok(this(call)?.layout.borrow().font_scale.into()),
        |call| {
            let scale = call.get(0)?;
            change_style(call, |layout| {
                layout.font_scale = scale;
                Ok(())
            })
        },
    )
    .property(
        "timeScale",
        |call| Ok(this(call)?.layout.borrow().time_scale.into()),
        |call| {
            let scale = call.get(0)?;
            change_style(call, |layout| {
                layout.time_scale = scale;
                Ok(())
            })
        },
    )
    .property(
        "vertical",
        |call| Ok(this(call)?.layout.borrow().options.is_vertical.into()),
        |call| {
            let is_vertical = call.get(0)?;
            change_style(call, |layout| {
                layout.options.is_vertical = is_vertical;
                Ok(())
            })
        },
    )
    .getter("renderText", |call| {
        Ok(this(call)?.layout.borrow().plain.as_str().into())
    })
    .getter("renderOver", |call| {
        Ok(this(call)?.layout.borrow().is_over.into())
    })
    .getter("renderDelay", |call| {
        let this = this(call)?;
        let layout = this.layout.borrow();
        Ok((layout.delay * layout.time_scale).into())
    })
    .getter("renderLines", |call| {
        Ok(this(call)?.layout.borrow().line_count().into())
    })
    .getter("maxScrollLine", |call| {
        Ok(this(call)?.layout.borrow().last_scroll_line().into())
    })
    .getter("maxScrollOffset", |call| {
        Ok(this(call)?.layout.borrow().scroll_space().into())
    })
    .getter("renderCount", |call| Ok(this(call)?.layout.borrow().count.into()))
    .getter("renderLeft", |call| edge(call, 0))
    .getter("renderTop", |call| edge(call, 1))
    .getter("renderRight", |call| edge(call, 2))
    .getter("renderBottom", |call| edge(call, 3));
    style::define_properties(builder).register(global);
}
