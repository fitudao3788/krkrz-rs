//! 文字組みの書式。

use krkrz_tjs2::{FromValue, Object, Result, Str, Value};

/// 文字の装飾。
#[derive(Clone, PartialEq)]
pub struct Style {
    pub face: Str,
    pub bold: bool,
    pub italic: bool,
    pub size: f64,
    pub big_size: f64,
    pub small_size: f64,
    pub color: u32,
    pub ruby_size: f64,
    pub ruby_offset: f64,
    pub shadow: bool,
    pub shadow_color: u32,
    pub shadow_distance: i32,
    pub edge: bool,
    pub edge_color: u32,
    pub line_spacing: f64,
    pub pitch: f64,
    /// 行の高さの下限。
    pub line_size: f64,
    /// 負なら左、0 なら中央、正なら右にそろえる。
    pub align: i32,
    /// 負なら上、0 なら中央、正なら下にそろえる。
    pub vertical_align: i32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            face: "normal".into(),
            bold: false,
            italic: false,
            size: 24.0,
            big_size: 48.0,
            small_size: 12.0,
            color: 0xffff_ffff,
            ruby_size: 10.0,
            ruby_offset: -2.0,
            shadow: true,
            shadow_color: 0xff00_0000,
            shadow_distance: 1,
            edge: false,
            edge_color: 0xff00_80ff,
            line_spacing: 6.0,
            pitch: 0.0,
            line_size: 24.0,
            align: -1,
            vertical_align: -1,
        }
    }
}

macro_rules! style_members {
    ($($field:ident: $kind:ty => $name:literal, $property:literal;)*) => {
        impl Style {
            fn set(&mut self, name: &str, value: &Value) -> Result<()> {
                match name {
                    $($name => self.$field = <$kind>::from_value(value)?,)*
                    _ => {}
                }
                Ok(())
            }

            /// `source` にある項目だけを変える。
            pub fn assign(&mut self, source: &Object) -> Result<()> {
                let value = |name: &str| source.slot(&name.into()).filter(|value| !value.is_void());
                if let Some(size) = value("fontsize") {
                    self.resize(f64::from_value(&size)?);
                }
                for name in [$($name),*] {
                    if let Some(value) = value(name) {
                        self.set(name, &value)?;
                    }
                }
                Ok(())
            }
        }

        /// 既定の装飾を読み書きするプロパティを足す。
        pub fn define_properties(builder: krkrz_tjs2::ClassBuilder) -> krkrz_tjs2::ClassBuilder {
            builder$(
                .property(
                    $property,
                    |call| Ok(super::this(call)?.layout.borrow().default.$field.clone().into()),
                    |call| super::change_style(call, |layout| layout.default.set($name, call.arg(0))),
                )
            )*
        }
    };
}

// 辞書での名前と、プロパティの名前。
style_members! {
    face: Str => "face", "defaultFace";
    bold: bool => "bold", "defaultBold";
    italic: bool => "italic", "defaultItalic";
    size: f64 => "fontsize", "defaultFontSize";
    big_size: f64 => "bigfontsize", "defaultBigFontSize";
    small_size: f64 => "smallfontsize", "defaultSmallFontSize";
    color: u32 => "color", "defaultChColor";
    ruby_size: f64 => "rubysize", "defaultRubySize";
    ruby_offset: f64 => "rubyoffset", "defaultRubyOffset";
    shadow: bool => "shadow", "defaultShadow";
    shadow_color: u32 => "shadowcolor", "defaultShadowColor";
    shadow_distance: i32 => "shadowdiff", "defaultShadowDiff";
    edge: bool => "edge", "defaultEdge";
    edge_color: u32 => "edgecolor", "defaultEdgeColor";
    line_spacing: f64 => "linespacing", "defaultLineSpacing";
    pitch: f64 => "pitch", "defaultPitch";
    line_size: f64 => "linesize", "defaultLineSize";
    align: i32 => "align", "defaultAlign";
    vertical_align: i32 => "valign", "defaultValign";
}

impl Style {
    /// 文字の大きさと、それに合わせて決まる大きさを変える。
    fn resize(&mut self, size: f64) {
        self.size = size;
        self.big_size = size * 2.0;
        self.small_size = size / 2.0;
        self.ruby_size = size / 3.0;
        self.line_size = size;
    }

    /// 行の組み方のほかを `source` に合わせる。
    pub fn copy_look(&mut self, source: &Self) {
        self.copy_font(source);
        (self.color, self.ruby_offset) = (source.color, source.ruby_offset);
        (self.shadow, self.shadow_color, self.shadow_distance) =
            (source.shadow, source.shadow_color, source.shadow_distance);
        (self.edge, self.edge_color) = (source.edge, source.edge_color);
    }

    pub fn copy_font(&mut self, source: &Self) {
        self.face = source.face.clone();
        (self.bold, self.italic) = (source.bold, source.italic);
        (self.size, self.ruby_size) = (source.size, source.ruby_size);
    }

    /// `onFontChange` で伝える内容が同じかどうか。
    pub fn has_same_font(&self, other: &Self) -> bool {
        (&self.face, self.bold, self.italic) == (&other.face, other.bold, other.italic)
    }
}
