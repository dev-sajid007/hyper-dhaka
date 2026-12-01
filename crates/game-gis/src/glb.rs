//! Minimal glTF 2.0 binary (GLB) writer: one node + mesh per layer, flat
//! shaded triangles with POSITION, NORMAL, TEXCOORD_0 and COLOR_0 (normalised u8 RGBA),
//! u32 indices and a single vertex-coloured PBR material.

use serde_json::{json, Value};

use crate::mesh::Tri;

fn pad4(buf: &mut Vec<u8>, byte: u8) {
    while !buf.len().is_multiple_of(4) {
        buf.push(byte);
    }
}

pub fn write_glb(layers: &[(&str, &[Tri])]) -> Vec<u8> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::<Value>::new();
    let mut accessors = Vec::<Value>::new();
    let mut meshes = Vec::<Value>::new();
    let mut nodes = Vec::<Value>::new();

    let mut push_view = |bin: &mut Vec<u8>, data: &[u8], target: u32| -> usize {
        pad4(bin, 0);
        let offset = bin.len();
        bin.extend_from_slice(data);
        views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": data.len(), "target": target }));
        views.len() - 1
    };

    for (name, tris) in layers {
        if tris.is_empty() {
            continue;
        }
        let count = tris.len() * 3;
        let mut pos = Vec::with_capacity(count * 12);
        let mut nrm = Vec::with_capacity(count * 12);
        let mut col = Vec::with_capacity(count * 4);
        let mut uvs = Vec::with_capacity(count * 8);
        let mut idx = Vec::with_capacity(count * 4);
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for (ti, t) in tris.iter().enumerate() {
            for (k, v) in t.v.iter().enumerate() {
                for a in 0..3 {
                    pos.extend_from_slice(&v.p[a].to_le_bytes());
                    nrm.extend_from_slice(&t.n[a].to_le_bytes());
                    min[a] = min[a].min(v.p[a]);
                    max[a] = max[a].max(v.p[a]);
                }
                col.extend_from_slice(&v.c);
                uvs.extend_from_slice(&v.uv[0].to_le_bytes());
                uvs.extend_from_slice(&v.uv[1].to_le_bytes());
                idx.extend_from_slice(&((ti * 3 + k) as u32).to_le_bytes());
            }
        }
        const ARRAY_BUFFER: u32 = 34962;
        const ELEMENT_ARRAY_BUFFER: u32 = 34963;
        let vp = push_view(&mut bin, &pos, ARRAY_BUFFER);
        let vn = push_view(&mut bin, &nrm, ARRAY_BUFFER);
        let vc = push_view(&mut bin, &col, ARRAY_BUFFER);
        let vu = push_view(&mut bin, &uvs, ARRAY_BUFFER);
        let vi = push_view(&mut bin, &idx, ELEMENT_ARRAY_BUFFER);
        let base = accessors.len();
        accessors.push(
            json!({ "bufferView": vp, "componentType": 5126, "count": count, "type": "VEC3", "min": min, "max": max }),
        );
        accessors.push(json!({ "bufferView": vn, "componentType": 5126, "count": count, "type": "VEC3" }));
        accessors.push(
            json!({ "bufferView": vc, "componentType": 5121, "normalized": true, "count": count, "type": "VEC4" }),
        );
        accessors.push(json!({ "bufferView": vu, "componentType": 5126, "count": count, "type": "VEC2" }));
        accessors.push(json!({ "bufferView": vi, "componentType": 5125, "count": count, "type": "SCALAR" }));
        meshes.push(json!({
            "name": name,
            "primitives": [{
                "attributes": { "POSITION": base, "NORMAL": base + 1, "COLOR_0": base + 2, "TEXCOORD_0": base + 3 },
                "indices": base + 4,
                "material": 0,
                "mode": 4
            }]
        }));
        nodes.push(json!({ "name": name, "mesh": meshes.len() - 1 }));
    }
    pad4(&mut bin, 0);

    let doc = json!({
        "asset": { "version": "2.0", "generator": "hyper-dhaka game-gis", "copyright": "© OpenStreetMap contributors (ODbL)" },
        "scene": 0,
        "scenes": [{ "nodes": (0..nodes.len()).collect::<Vec<_>>() }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": [{
            "name": "vertex-colour",
            "pbrMetallicRoughness": { "baseColorFactor": [1.0, 1.0, 1.0, 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.92 }
        }],
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{ "byteLength": bin.len() }]
    });
    let mut json_bytes = serde_json::to_vec(&doc).expect("glTF JSON serialises");
    pad4(&mut json_bytes, b' ');

    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{Layer, MeshSet};

    fn u32_at(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
    }

    #[test]
    fn writes_valid_glb_container() {
        let mut m = MeshSet::default();
        m.prism(
            Layer::FacadePlain,
            Layer::Roofs,
            &[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            0.0,
            3.0,
            [0.8; 3],
            [0.6; 3],
        );
        let layers: Vec<(&str, &[Tri])> = m.layers.iter().map(|(l, t)| (l.name(), t.as_slice())).collect();
        let glb = write_glb(&layers);
        assert_eq!(&glb[0..4], b"glTF");
        assert_eq!(u32_at(&glb, 4), 2);
        assert_eq!(u32_at(&glb, 8) as usize, glb.len());
        let json_len = u32_at(&glb, 12) as usize;
        assert_eq!(&glb[16..20], b"JSON");
        assert_eq!(json_len % 4, 0);
        let doc: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        let bin_len = u32_at(&glb, 20 + json_len) as usize;
        assert_eq!(&glb[24 + json_len..28 + json_len], b"BIN\0");
        assert_eq!(doc["buffers"][0]["byteLength"].as_u64().unwrap() as usize, bin_len);
        assert_eq!(doc["meshes"].as_array().unwrap().len(), 2);
        // Every buffer view fits inside the binary chunk and is 4-byte aligned.
        for v in doc["bufferViews"].as_array().unwrap() {
            let (o, l) = (v["byteOffset"].as_u64().unwrap() as usize, v["byteLength"].as_u64().unwrap() as usize);
            assert!(o % 4 == 0 && o + l <= bin_len);
        }
        let pos = &doc["accessors"][0];
        assert_eq!(pos["max"][1].as_f64().unwrap(), 3.0);
    }
}
