//! モデルの部品を、貼り付ける格子に直す。

use std::collections::BTreeMap;

use eluna::{EmoteMeshPatch, EmoteRuntime, EmoteStaticScene, EmoteStaticSprite};
use krkrz_graphics::{
    Bitmap, Blend, Method, Rect,
    mesh::{MaskUse, Mesh, Vertex, Wipe},
};

use rayon::prelude::*;

use crate::model::Model;

/// 1 つの部品を分ける数の上限。
const LARGEST_DIVISION: f64 = 64.0;

/// モデル全体を置く位置と姿勢。
pub struct Pose {
    pub coordinate: [f64; 2],
    pub angle: f64,
    pub scale: f64,
    pub division_ratio: f64,
    /// 描く先に合わせる変形 (m11, m21, m12, m22, m14, m24)。
    affine: [f64; 6],
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            coordinate: [0.0; 2],
            angle: 0.0,
            scale: 1.0,
            division_ratio: 1.0,
            affine: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

impl Pose {
    pub fn set_affine(&mut self, matrix: [f64; 6]) {
        self.affine = matrix;
    }

    /// モデルの座標を、描く先の座標に直す計算。
    fn placing(&self) -> impl Fn([f64; 2]) -> [f64; 2] {
        let ((sin, cos), scale, [left, top]) = (self.angle.sin_cos(), self.scale, self.coordinate);
        let [m11, m21, m12, m22, m14, m24] = self.affine;
        move |[x, y]| {
            let x_turned = (x * cos - y * sin) * scale + left;
            let y_turned = (x * sin + y * cos) * scale + top;
            [
                m11 * x_turned + m12 * y_turned + m14,
                m21 * x_turned + m22 * y_turned + m24,
            ]
        }
    }
}

/// `bm` の下位 4 ビットが表す重ね方。
fn method(blend_mode: u32) -> Method {
    match blend_mode & 0xf {
        1 => Method::PsAdditive,
        2 | 5 => Method::PsSubtractive,
        3 => Method::PsMultiplicative,
        4 => Method::PsScreen,
        _ => Method::AlphaOnAlpha,
    }
}

/// 部品の中での位置 (0 から 1) を、モデルの座標に直す計算。
fn positioning(sprite: &EmoteStaticSprite) -> impl Fn([f32; 2]) -> [f64; 2] {
    let (sin, cos) = f64::from(sprite.rotation_degrees).to_radians().sin_cos();
    let [m11, m12, m21, m22, tx, ty] = sprite.world_transform.map(f64::from);
    move |[u, v]| {
        let x = f64::from((u - 0.5) * sprite.width * sprite.scale_x);
        let y = f64::from((v - 0.5) * sprite.height * sprite.scale_y);
        let x_turned = f64::from(sprite.center_x) + x * cos - y * sin;
        let y_turned = f64::from(sprite.center_y) + x * sin + y * cos;
        [
            m11 * x_turned + m12 * y_turned + tx,
            m21 * x_turned + m22 * y_turned + ty,
        ]
    }
}

/// 四隅の色を `[赤, 緑, 青, 不透明度]` にした、左上、右上、右下、左下の値。
fn corner_tints(sprite: &EmoteStaticSprite) -> [[f32; 4]; 4] {
    // 0x10 のときは、0x80 で元の明るさになる。
    let full = if sprite.blend_mode & 0xf0 == 0x10 {
        128.0
    } else {
        255.0
    };
    sprite.corner_colors.map(|color| {
        let [red, green, blue, alpha] = color.to_be_bytes().map(f32::from);
        [red / full, green / full, blue / full, alpha / 255.0]
    })
}

fn division(count: u32, ratio: f64) -> usize {
    (f64::from(count) * ratio).round().clamp(1.0, LARGEST_DIVISION) as usize
}

/// マスクを少しずつ広げる設定。
fn wipe(sprite: &EmoteStaticSprite) -> Option<Wipe> {
    /// 拭き取りのできるレイヤーの種類。
    const WIPE_LAYER: i64 = 12;
    let info = &sprite.draw_frame_info;
    (info.layer_type == WIPE_LAYER && info.stencil_wipe_enabled).then_some(Wipe {
        scale: info.stencil_wipe_scale,
        bias: info.stencil_wipe_bias,
    })
}

/// 格子に直す前の部品。
struct Part<'a> {
    sprite: &'a EmoteStaticSprite,
    texture: Bitmap,
    masks: Vec<MaskUse>,
}

impl<'a> Part<'a> {
    fn new(sprite: &'a EmoteStaticSprite, model: &Model, masks: Vec<MaskUse>) -> Option<Self> {
        Some(Self {
            sprite,
            texture: model.texture(sprite.texture_resource_index)?,
            masks,
        })
    }
}

/// 頂点が多いので、並列に計算する。
fn meshes(parts: Vec<Part>, pose: &Pose, color: [f32; 4]) -> Vec<Mesh> {
    parts
        .into_par_iter()
        .with_max_len(1)
        .map(|part| mesh(part, pose, color))
        .collect()
}

fn mesh(
    Part {
        sprite,
        texture,
        masks,
    }: Part,
    pose: &Pose,
    color: [f32; 4],
) -> Mesh {
    let patch: Option<&EmoteMeshPatch> = sprite.mesh.as_ref();
    let (across, down) = patch.map_or((1, 1), |patch| {
        (
            division(patch.division_x, pose.division_ratio),
            division(patch.division_y, pose.division_ratio),
        )
    });
    let tints = corner_tints(sprite);
    let (width, height) = (texture.width() as f32, texture.height() as f32);
    let (position, place) = (positioning(sprite), pose.placing());
    let mut vertices = Vec::with_capacity((across + 1) * (down + 1));
    for row in 0..=down {
        for column in 0..=across {
            let (u, v) = (column as f32 / across as f32, row as f32 / down as f32);
            let [x, y] = place(position(patch.map_or([u, v], |patch| patch.sample(u, v))));
            vertices.push(Vertex {
                x: x as f32,
                y: y as f32,
                u: (sprite.uv_left + (sprite.uv_right - sprite.uv_left) * u) * width,
                v: (sprite.uv_top + (sprite.uv_bottom - sprite.uv_top) * v) * height,
                tint: std::array::from_fn(|index| {
                    let above = tints[0][index] * (1.0 - u) + tints[1][index] * u;
                    let below = tints[3][index] * (1.0 - u) + tints[2][index] * u;
                    (above * (1.0 - v) + below * v) * color[index]
                }),
            });
        }
    }
    let opacity = (sprite.opacity * 255.0).round().clamp(0.0, 255.0) as i32;
    Mesh {
        texture,
        vertices,
        columns: across + 1,
        blend: Blend::new(method(sprite.blend_mode), opacity, false),
        masks,
        wipe: None,
    }
}

/// 内側だけを描かせるかと、次にたどる持ち主。
type Masked<'a> = (Option<bool>, Option<&'a [u64]>);

/// 部品を切り抜くマスク。元になる部品の形を重ねたもの。
struct Masks<'a> {
    scene: &'a EmoteStaticScene,
    /// マスクの持ち主か、マスクの中にある層。値は、内側だけを描かせるかと、次にたどる持ち主。
    layers: BTreeMap<&'a [u64], Masked<'a>>,
    /// 使うと決まったマスクの持ち主。
    owners: Vec<&'a [u64]>,
}

impl<'a> Masks<'a> {
    fn new(scene: &'a EmoteStaticScene) -> Self {
        let layers = scene.layer_states.iter().filter_map(|state| {
            let info = &state.draw_frame_info;
            let is_inside = scene
                .composite_mask_sources_by_key
                .contains_key(&info.native_draw_key)
                .then_some(info.stencil_phase);
            let is_inside =
                is_inside.and_then(|phase| [None, Some(true), Some(false), None][phase as usize & 3]);
            let parent = info.stencil_parent_native_key.as_ref().map(|key| key.as_slice());
            (is_inside.is_some() || parent.is_some())
                .then_some((info.native_draw_key.as_slice(), (is_inside, parent)))
        });
        Self {
            scene,
            layers: layers.collect(),
            owners: Vec::new(),
        }
    }

    /// 部品にかかるすべてのマスク。入れ子のモデルの中の部品には、外側のモデルのマスクもかかる。
    fn uses(&mut self, sprite: &'a EmoteStaticSprite) -> Vec<MaskUse> {
        let mut uses = Vec::new();
        let mut place = sprite.draw_frame_info.native_draw_key.as_slice();
        let mut owner = sprite
            .draw_frame_info
            .stencil_parent_native_key
            .as_ref()
            .map(|key| key.as_slice());
        loop {
            while let Some(key) = owner {
                let (is_inside, next) = self.layers.get(key).copied().unwrap_or_default();
                if let Some(is_inside) = is_inside {
                    uses.push(MaskUse {
                        index: self.index(key),
                        is_inside,
                    });
                }
                (place, owner) = (key, next);
            }
            let Some((_, outer)) = place.split_last().filter(|(_, outer)| !outer.is_empty()) else {
                return uses;
            };
            place = outer;
            owner = self.layers.get(outer).and_then(|(_, parent)| *parent);
        }
    }

    fn index(&mut self, owner: &'a [u64]) -> usize {
        self.owners
            .iter()
            .position(|known| *known == owner)
            .unwrap_or_else(|| {
                self.owners.push(owner);
                self.owners.len() - 1
            })
    }

    /// 元の部品は、見せるための不透明度が 0 でもマスクになる。
    fn meshes(&self, model: &Model, pose: &Pose) -> Vec<Vec<Mesh>> {
        let sources = |owner: &&[u64]| {
            let by_owner = &self.scene.composite_mask_sources_by_key;
            let keys = by_owner
                .iter()
                .find(|(key, _)| key.as_slice() == *owner)
                .map_or(&[][..], |(_, keys)| keys);
            let sprites = self
                .scene
                .sprites
                .iter()
                .filter(|sprite| keys.contains(&sprite.draw_frame_info.native_draw_key));
            let parts: Vec<Part> = sprites
                .filter_map(|sprite| Part::new(sprite, model, Vec::new()))
                .collect();
            let wipes: Vec<Option<Wipe>> = parts.iter().map(|part| wipe(part.sprite)).collect();
            meshes(parts, pose, [1.0; 4])
                .into_iter()
                .zip(wipes)
                .map(|(mut mesh, wipe)| {
                    mesh.blend = Blend::new(Method::AlphaOnAlpha, 255, false);
                    if wipe.is_some() {
                        // 拭き取りの形は、画像の不透明度だけで決まる。
                        mesh.vertices.iter_mut().for_each(|vertex| vertex.tint = [1.0; 4]);
                    }
                    Mesh { wipe, ..mesh }
                })
                .collect()
        };
        self.owners.iter().map(sources).collect()
    }
}

/// モデルを描き、変わった範囲を返す。
pub fn draw(
    image: &mut Bitmap,
    clip: Rect,
    runtime: &EmoteRuntime,
    model: &Model,
    pose: &Pose,
    color: [f32; 4],
) -> Rect {
    let mut masks = Masks::new(runtime.scene());
    let shown = runtime.sprites().iter().filter(|sprite| {
        sprite.visible
            && sprite.opacity > 0.0
            && sprite.draw_frame_info.submitted_to_draw_frame
            && !sprite.feedback_history
    });
    let parts = shown
        .filter_map(|sprite| Part::new(sprite, model, masks.uses(sprite)))
        .collect();
    image.draw_meshes(clip, &meshes(parts, pose, color), &masks.meshes(model, pose))
}
