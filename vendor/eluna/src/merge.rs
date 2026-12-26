//! Joins models that refer to each other's parts (krkrz-rs addition).
//!
//! The native resource manager looks motions up across every loaded file, so a
//! head, a body and a timeline can live in separate files.

use std::collections::BTreeSet;

use crate::psb::{PsbFile, PsbResourceRange, PsbValue};

type Members = Vec<(String, PsbValue)>;

/// One file to join: its data, its tree, and its pixel resources.
pub(crate) struct Part<'a> {
    pub data: &'a [u8],
    pub psb: &'a PsbFile,
    pub pixels: BTreeSet<usize>,
}

/// Where the names and resources of one file end up in the joined model.
struct Shift {
    part: usize,
    sources: BTreeSet<String>,
    resources: u32,
    extra_resources: u32,
}

impl Shift {
    fn source_name(&self, name: &str) -> String {
        if self.part == 0 { name.to_owned() } else { format!("{name}@{}", self.part) }
    }

    fn apply(&self, value: &PsbValue) -> PsbValue {
        match value {
            PsbValue::Resource(index) => PsbValue::Resource(index + self.resources),
            PsbValue::ExtraResource(index) => PsbValue::ExtraResource(index + self.extra_resources),
            PsbValue::List(values) => PsbValue::List(values.iter().map(|value| self.apply(value)).collect()),
            PsbValue::Object(fields) => {
                let shifted = fields.iter().map(|(name, value)| {
                    let value = match value {
                        PsbValue::String(source) if name == "src" && self.sources.contains(source) => {
                            PsbValue::String(self.source_name(source))
                        }
                        _ => self.apply(value),
                    };
                    (name.clone(), value)
                });
                PsbValue::Object(shifted.collect())
            }
            _ => value.clone(),
        }
    }
}

fn members<'a>(psb: &'a PsbFile, name: &str) -> &'a [(String, PsbValue)] {
    psb.root.field(name).and_then(PsbValue::as_object).unwrap_or_default()
}

fn member_mut<'a>(members: &'a mut Members, name: &str) -> Option<&'a mut PsbValue> {
    members.iter_mut().find(|(existing, _)| existing == name).map(|(_, value)| value)
}

/// Adds the motions of `object`. A motion that already exists is kept.
fn add_object(objects: &mut Members, name: &str, object: PsbValue) {
    let Some(PsbValue::Object(existing)) = member_mut(objects, name) else {
        objects.push((name.to_owned(), object));
        return;
    };
    let PsbValue::Object(added) = object else { return };
    for (field, value) in added {
        match (member_mut(existing, &field), value) {
            (None, value) => existing.push((field, value)),
            (Some(PsbValue::Object(motions)), PsbValue::Object(new_motions)) => {
                for (motion, value) in new_motions {
                    if member_mut(motions, &motion).is_none() {
                        motions.push((motion, value));
                    }
                }
            }
            _ => {}
        }
    }
}

fn copy_resource(data: &mut Vec<u8>, bytes: Option<&[u8]>) -> PsbResourceRange {
    let bytes = bytes.unwrap_or_default();
    let range = PsbResourceRange { offset: data.len() as u64, length: bytes.len() as u64 };
    data.extend_from_slice(bytes);
    range
}

/// Joins the files. Pixels are not copied: resources of file `n` follow those
/// of the files before it, so callers can fetch them from the original.
pub(crate) fn merge(parts: &[Part]) -> Option<(Vec<u8>, PsbFile)> {
    let first = parts.first()?.psb;
    let (mut data, mut resources, mut extra_resources) = (Vec::new(), Vec::new(), Vec::new());
    let (mut objects, mut sources) = (Members::new(), Members::new());
    for (index, part) in parts.iter().enumerate() {
        let shift = Shift {
            part: index,
            sources: members(part.psb, "source").iter().map(|(name, _)| name.clone()).collect(),
            resources: resources.len() as u32,
            extra_resources: extra_resources.len() as u32,
        };
        for (name, object) in members(part.psb, "object") {
            add_object(&mut objects, name, shift.apply(object));
        }
        for (name, source) in members(part.psb, "source") {
            sources.push((shift.source_name(name), shift.apply(source)));
        }
        for resource in 0..part.psb.resources.len() {
            let bytes = part.psb.resource_bytes(part.data, resource).filter(|_| !part.pixels.contains(&resource));
            resources.push(copy_resource(&mut data, bytes));
        }
        for resource in 0..part.psb.extra_resources.len() {
            extra_resources.push(copy_resource(&mut data, part.psb.extra_resource_bytes(part.data, resource)));
        }
    }
    let mut root: Members =
        first.root.as_object()?.iter().filter(|(name, _)| name != "object" && name != "source").cloned().collect();
    root.push(("object".to_owned(), PsbValue::Object(objects)));
    root.push(("source".to_owned(), PsbValue::Object(sources)));
    let psb = PsbFile {
        header: first.header,
        version: first.version,
        encrypted: false,
        checksum: None,
        names: Vec::new(),
        strings: Vec::new(),
        resources,
        extra_resources,
        root: PsbValue::Object(root),
    };
    Some((data, psb))
}
