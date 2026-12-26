use super::*;

/// 長さを前に付ける。
fn sized(content: &[u8]) -> Vec<u8> {
    [&(content.len() as u32).to_be_bytes(), content].concat()
}

fn block(key: &[u8; 4], content: &[u8]) -> Vec<u8> {
    [b"8BIM", &key[..], &sized(content)].concat()
}

fn text(text: &str) -> Vec<u8> {
    let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    [&(text.encode_utf16().count() as u32).to_be_bytes(), &units[..]].concat()
}

fn numbers(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

struct Record {
    area: [i32; 4],
    channels: Vec<(i16, Vec<u8>)>,
    mask: Vec<u8>,
    blocks: Vec<u8>,
}

fn file(records: &[Record], merged: &[u8]) -> Vec<u8> {
    let mut list = (-(records.len() as i16)).to_be_bytes().to_vec();
    for record in records {
        list.extend(numbers(&record.area));
        list.extend((record.channels.len() as u16).to_be_bytes());
        for (id, content) in &record.channels {
            list.extend(id.to_be_bytes());
            list.extend((content.len() as u32).to_be_bytes());
        }
        list.extend(b"8BIMmul \x80\x01\x02\0");
        let extra = [&sized(&record.mask)[..], &sized(&[]), b"\x03abc", &record.blocks].concat();
        list.extend(sized(&extra));
    }
    for (_, content) in records.iter().flat_map(|record| &record.channels) {
        list.extend(content);
    }
    let guides = numbers(&[1, 576, 288, 2, 100]);
    let guides = [&guides[..], b"\0", &numbers(&[200]), b"\x01"].concat();
    let guides = [b"8BIM\x04\x08\0\0", &sized(&guides)[..]].concat();
    let header = b"8BPS\0\x01\0\0\0\0\0\0\0\x04\0\0\0\x02\0\0\0\x03\0\x08\0\x03\0\0\0\0";
    [&header[..], &sized(&guides), &sized(&sized(&list)), merged].concat()
}

fn hidden_folder_and_layer() -> Psd {
    let empty = |kind: i32, name: &str| Record {
        area: [0; 4],
        channels: vec![(0, vec![0, 0])],
        mask: Vec::new(),
        blocks: [block(b"luni", &text(name)), block(b"lsct", &numbers(&[kind]))].concat(),
    };
    let layer = Record {
        // 上、左、下、右。
        area: [1, 1, 3, 4],
        channels: vec![
            // 縮めていないもの、PackBits、zlib で差を縮めたもの。
            (0, vec![0, 0, 1, 2, 3, 4, 5, 6]),
            (1, vec![0, 1, 0, 2, 0, 4, 0xfe, 9, 2, 7, 8, 9]),
            (2, {
                use std::io::Write;
                let mut encoder = flate2::write::ZlibEncoder::new(vec![0, 3], flate2::Compression::fast());
                encoder.write_all(&[10, 1, 1, 20, 1, 1]).unwrap();
                encoder.finish().unwrap()
            }),
            (-1, vec![0, 0, 255, 255, 255, 255, 255, 100]),
            (-2, vec![0, 0, 128, 255]),
        ],
        mask: [numbers(&[1, 1, 2, 3]), vec![0, 0, 0, 0]].concat(),
        blocks: [block(b"luni", &text("絵/1")), block(b"iOpa", &[200, 0, 0, 0])].concat(),
    };
    let merged = [&[0, 0][..], &(0..24).collect::<Vec<u8>>()].concat();
    Psd::new(file(
        &[empty(3, "</Layer group>"), layer, empty(1, "顔")],
        &merged,
    ))
    .unwrap()
}

#[test]
fn reads_layers_and_folders() {
    let mut psd = hidden_folder_and_layer();
    assert_eq!((psd.width, psd.height, psd.layers.len()), (3, 2, 3));
    let [end, layer, folder] = &psd.layers[..] else {
        panic!()
    };
    assert_eq!((end.kind, folder.kind), (LayerKind::Hidden, LayerKind::Folder));
    assert_eq!((layer.parent, folder.parent), (Some(2), None));
    assert_eq!(
        (layer.name.as_deref(), &layer.raw_name[..]),
        (Some("絵/1"), &b"abc"[..])
    );
    assert_eq!(
        (layer.opacity, layer.fill_opacity, layer.is_clipped),
        (128, 200, true)
    );
    assert_eq!((layer.is_visible(), &layer.blend), (false, b"mul "));
    let guides = psd.guides.as_ref().unwrap();
    assert_eq!(
        (&guides.vertical[..], &guides.horizontal[..]),
        (&[100][..], &[200][..])
    );
    assert_eq!(psd.assign_ids(5), 3);
    assert_eq!(psd.layers[2].id, 8);
}

#[test]
fn expands_every_compression() {
    let psd = hidden_folder_and_layer();
    let layer = &psd.layers[1];
    let image = psd.layer_image(layer, Part::Image).unwrap().unwrap();
    assert_eq!(
        image.pixels(),
        [
            0xff01_090a,
            0xff02_090b,
            0xff03_090c,
            0xff04_0714,
            0xff05_0815,
            0x6406_0916
        ]
    );
    let masked = psd.layer_image(layer, Part::Masked).unwrap().unwrap();
    let alphas: Vec<u32> = masked.pixels().iter().map(|pixel| pixel >> 24).collect();
    assert_eq!(alphas, [128, 255, 0, 0, 0, 0]);
    let mask = psd.layer_image(layer, Part::Mask).unwrap().unwrap();
    assert_eq!(mask.pixels(), [0xff80_8080, 0xffff_ffff]);
    assert!(psd.layer_image(&psd.layers[0], Part::Image).unwrap().is_none());
    assert_eq!(psd.merged_image().unwrap().pixels()[1], 0x1301_070d);
}

#[test]
fn rejects_broken_files() {
    let bytes = hidden_folder_and_layer().source.to_vec();
    for length in 0..bytes.len() {
        let _ = Psd::new(bytes[..length].to_vec()).map(|psd| {
            let _ = psd.merged_image();
            psd.layers.iter().for_each(|layer| {
                let _ = psd.layer_image(layer, Part::Masked);
            });
        });
    }
}

#[test]
fn reads_slices_in_a_descriptor() {
    fn named(name: &[u8], kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        [&sized(name)[..], kind, content].concat()
    }
    fn object(count: u32, items: &[Vec<u8>]) -> Vec<u8> {
        [
            &text("")[..],
            &sized(b"null"),
            &count.to_be_bytes(),
            &items.concat(),
        ]
        .concat()
    }
    let long = |name: &[u8], value: i32| named(name, b"long", &value.to_be_bytes());
    let sides = [
        long(b"Top ", 1),
        long(b"Left", 2),
        long(b"Btom", 3),
        long(b"Rght", 4),
    ];
    let kind = [sized(b"kind"), sized(b"noImage")].concat();
    let slice = [
        long(b"sliceID", 5),
        named(b"Type", b"enum", &kind),
        named(b"Nm  ", b"TEXT", &text("名")),
    ];
    let slices = [&1u32.to_be_bytes()[..], b"Objc", &object(3, &slice)].concat();
    let bytes = object(
        2,
        &[
            named(b"bounds", b"Objc", &object(4, &sides)),
            named(b"slices", b"VlLs", &slices),
        ],
    );
    let slices = Slices::from_descriptor(&Descriptor::read(&mut Reader::new(&bytes)).unwrap());
    assert_eq!((slices.area.left, slices.area.bottom), (2, 3));
    let slice = &slices.slices[0];
    assert_eq!((slice.id, slice.kind, slice.name.as_str()), (5, 0, "名"));
}

/// 書き出して、読み直したもの。
fn reread(psd: &Psd) -> Psd {
    Psd::new(psd.to_bytes()).unwrap()
}

#[test]
fn writes_back_the_same_bytes() {
    let mut psd = hidden_folder_and_layer();
    let bytes = psd.to_bytes();
    assert_eq!(bytes, *psd.source);
    psd.edit(1);
    assert_eq!(psd.to_bytes(), bytes);
}

#[test]
fn keeps_edits() {
    let mut psd = hidden_folder_and_layer();
    let layer = psd.edit(1).unwrap();
    layer.rename("新しい名前");
    layer.set_fill_opacity(77);
    layer.set_visible(true);
    layer.set_blend(*b"scrn");
    layer.edit_mask(|mask| mask.user.density = Some(100));
    let image = Bitmap::from_pixels(2, 1, vec![0x8011_2233, 0xff44_5566]);
    assert!(psd.set_pixels(1, &image));
    assert!(psd.set_mask_pixels(1, &Bitmap::new(3, 2, 7), (4, 5)));
    let psd = reread(&psd);
    let layer = &psd.layers[1];
    assert_eq!(layer.name.as_deref(), Some("新しい名前"));
    assert_eq!(
        (layer.fill_opacity, layer.is_visible(), &layer.blend),
        (77, true, b"scrn")
    );
    assert_eq!(
        psd.layer_image(layer, Part::Image).unwrap().unwrap().pixels(),
        image.pixels()
    );
    let mask = layer.mask.as_ref().unwrap();
    assert_eq!((mask.user.density, mask.area), (Some(100), Rect::new(4, 5, 3, 2)));
    assert_eq!(
        psd.layer_image(layer, Part::Mask).unwrap().unwrap().pixels(),
        [0xff07_0707; 6]
    );
    assert_eq!(layer.parent, Some(2));
}

#[test]
fn rearranges_layers() {
    let mut psd = Psd::blank(4, 4).unwrap();
    let image = Bitmap::new(1, 1, 0xff00_0000);
    for name in ["下", "中", "上"] {
        psd.add_layer(name, (0, 0), &image, *b"norm", 255, None).unwrap();
    }
    let names = |psd: &Psd| -> String { psd.layers.iter().filter_map(|layer| layer.name.clone()).collect() };
    assert_eq!(psd.move_beside(0, true), Some(1));
    assert_eq!(
        (names(&psd).as_str(), psd.move_beside(0, false)),
        ("中下上", None)
    );
    assert_eq!(psd.duplicate(0), Some(1));
    assert!(psd.move_layer(3, 0) && psd.delete(3) && !psd.delete(3));
    let psd = reread(&psd);
    assert_eq!(names(&psd), "上中中");
    let mut ids: Vec<i32> = psd.layers.iter().map(|layer| layer.id).collect();
    ids.dedup();
    assert_eq!(ids.len(), 3);

    let mut psd = hidden_folder_and_layer();
    let other = Psd::blank(4, 4).unwrap();
    assert_eq!(psd.group(2), Some(0..3));
    assert_eq!(psd.copy_layer(&other, 0, None), None);
    psd.add_layer("上", (0, 0), &image, *b"norm", 255, None).unwrap();
    assert_eq!(psd.move_beside(2, true), Some(3));
    assert_eq!(psd.layers[2].parent, Some(3));
    assert_eq!(psd.move_beside(0, true), Some(3));
}
