//! `psd://ファイル名/` に続く名前で、PSD の中のレイヤーを表す。
//!
//! `root/フォルダー名/レイヤー名.bmp` か `id/番号.bmp`。同じ名前のものは、下にあるほうを使う。

use std::{collections::BTreeSet, io};

use krkrz_graphics::{
    bmp::{self, Depth},
    psd::{Layer, LayerKind, Part, Psd},
};

const EXTENSION: &str = ".bmp";
const ID_FOLDER: &str = "id/";

pub fn layer_name(layer: &Layer) -> String {
    layer.name.clone().unwrap_or_else(|| {
        let name = crate::text::decode(&layer.raw_name).unwrap_or_default();
        String::from_utf16_lossy(&name)
    })
}

fn name_in_path(layer: &Layer) -> String {
    layer_name(layer).replace('/', "_").to_lowercase()
}

fn folder(psd: &Psd, layer: &Layer) -> String {
    let mut path = String::new();
    let mut parent = layer.parent;
    while let Some(index) = parent {
        let layer = &psd.layers[index];
        path.insert_str(0, &format!("{}/", name_in_path(layer)));
        parent = layer.parent;
    }
    format!("root/{path}")
}

fn pictures(psd: &Psd) -> impl Iterator<Item = &Layer> {
    psd.layers.iter().filter(|layer| layer.kind == LayerKind::Normal)
}

pub fn find<'a>(psd: &'a Psd, path: &str) -> Option<&'a Layer> {
    let path = path.strip_suffix(EXTENSION)?;
    if let Some(id) = path.strip_prefix(ID_FOLDER) {
        let is_number = id.bytes().all(|letter| letter.is_ascii_digit());
        let id: i32 = id.parse().ok().filter(|_| is_number)?;
        return pictures(psd).find(|layer| layer.id == id);
    }
    let (_, name) = path.rsplit_once('/')?;
    pictures(psd)
        .filter(|layer| name_in_path(layer) == name)
        .find(|layer| path.strip_suffix(name) == Some(&folder(psd, layer)))
}

/// フォルダーの直下にあるレイヤーのファイル名。
pub fn list(psd: &Psd, path: &str) -> Vec<String> {
    let names: BTreeSet<String> = if path == ID_FOLDER {
        pictures(psd).map(|layer| layer.id.to_string()).collect()
    } else {
        pictures(psd)
            .filter(|layer| folder(psd, layer) == path)
            .map(name_in_path)
            .collect()
    };
    names.into_iter().map(|name| name + EXTENSION).collect()
}

pub fn picture_file(psd: &Psd, layer: &Layer) -> io::Result<Option<Vec<u8>>> {
    let image = psd.layer_image(layer, Part::Masked)?;
    Ok(image.map(|image| bmp::encode(&image, Depth::ColorAlpha)))
}
