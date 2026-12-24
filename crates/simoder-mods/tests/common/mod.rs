//! Shared test fixtures for `simoder-mods` integration suites.

#![allow(dead_code)]

pub mod egb_assert;
pub mod egb_fixtures;
pub mod game_data;
pub mod prop_fixtures;
pub mod schema4;
pub mod shared_plot_extract;
pub mod symbols;
pub mod transport;

use std::borrow::Cow;
use std::fs;
use std::path::Path;

use simoder_core::Tgi;
use symbols::{property_id, resource_tgi};

/// Shared fixture target TGI in the retail sanitizer building group with the given instance.
///
/// The dictionary owns the PROP type and the sanitizer group; synthetic tests supply their own
/// instance while keeping the same verified PROP type and group.
pub fn target_tgi(instance: u32) -> Tgi {
    let mut tgi = resource_tgi("building.sanitizer");
    tgi.instance = instance;
    tgi
}

/// Retail sanitizer building PROP TGI from the canonical symbol dictionary.
pub fn sanitizer_tgi() -> Tgi {
    resource_tgi("building.sanitizer")
}

pub fn minimal_valid_png(width: u32, height: u32) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let pixels = vec![255u8; (width * height * 4) as usize];
        writer.write_image_data(&pixels).unwrap();
    }
    buf
}

pub fn minimal_valid_glb(include_bin_chunk: bool) -> Vec<u8> {
    let json: &[u8] = if include_bin_chunk {
        br#"{"asset":{"version":"2.0","generator":"simoder-test"},"buffers":[{"byteLength":4}]}"#
    } else {
        br#"{"asset":{"version":"2.0","generator":"simoder-test"}}"#
    };
    gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: Cow::Borrowed(json),
        bin: include_bin_chunk.then_some(Cow::Borrowed(&[0xAA, 0xBB, 0xCC, 0xDD])),
    }
    .to_vec()
    .unwrap()
}

pub fn write_authoring_patch_mod(dir: &Path, id: &str, name: &str, cost_value: f32) {
    fs::create_dir_all(dir).unwrap();
    let target = sanitizer_tgi();
    let upkeep = property_id("prop.upkeep_cost");
    let content = format!(
        "schemaVersion = 2\nformat = \"simoder.authoring\"\n\n\
         [metadata]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\nauthor = \"tester\"\n\n\
         [[patches]]\n\
         target = {{ type = \"0x{:08X}\", group = \"0x{:08X}\", instance = \"0x{:08X}\" }}\n\
         [[patches.properties]]\n\
         id = \"0x{:08X}\"\ntype = \"float\"\noperation = \"set\"\nvalue = {cost_value}\n",
        target.type_id, target.group, target.instance, upkeep,
    );
    fs::write(dir.join("mod.toml"), content).unwrap();
}
