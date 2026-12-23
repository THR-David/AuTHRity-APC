// src/bundle.rs
//
// Self-contained MOC & Air-Gapped Release Bundle (.zip) builder for AuTHRity Model Studio.
// Packages:
//   • `model.json`            — Single-source-of-truth pure `step_response` UnifiedModel
//   • `<Ctrl>_DCS_IO.csv`     — Complete DCS IO & unidirectional SP/SP_Target tag contract
//   • `manifest.json`         — Controller metadata, dimensions & SHA-256 checksums
//
// Uses standard PKZIP Store (Method 0) with CRC-32 via `flate2::Crc` and pure-Rust SHA-256
// so zero external zip crates are required and archives open natively on every OS & in `controller_host`.

use crate::model::StudioModel;
use anyhow::Result;
use flate2::Crc;
use serde_json::json;

/// Pure-Rust SHA-256 hex digest (lowercase 64-char hex).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{:08x}", word));
    }
    out
}

/// Build a standard PKZIP (Store method 0, CRC-32) archive in memory.
pub fn build_store_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central_dir = Vec::new();

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let mut crc = Crc::new();
        crc.update(data);
        let crc32 = crc.sum();
        let size = data.len() as u32;
        let local_offset = out.len() as u32;

        // Local File Header (30 bytes + name)
        out.extend_from_slice(&0x04034b50u32.to_le_bytes()); // signature
        out.extend_from_slice(&20u16.to_le_bytes());         // version needed (2.0)
        out.extend_from_slice(&0x0800u16.to_le_bytes());     // UTF-8 filename flag
        out.extend_from_slice(&0u16.to_le_bytes());          // compression method: 0 (Store)
        out.extend_from_slice(&0u16.to_le_bytes());          // mod time
        out.extend_from_slice(&0u16.to_le_bytes());          // mod date
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());          // compressed size
        out.extend_from_slice(&size.to_le_bytes());          // uncompressed size
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());          // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central Directory Header (46 bytes + name)
        central_dir.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central_dir.extend_from_slice(&0x0800u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());  // method 0 (Store)
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&crc32.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());  // extra len
        central_dir.extend_from_slice(&0u16.to_le_bytes());  // comment len
        central_dir.extend_from_slice(&0u16.to_le_bytes());  // disk number
        central_dir.extend_from_slice(&0u16.to_le_bytes());  // internal attrs
        central_dir.extend_from_slice(&0u32.to_le_bytes());  // external attrs
        central_dir.extend_from_slice(&local_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central_dir.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central_dir);

    // End of Central Directory Record (22 bytes)
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    out
}

/// Build the Release Bundle manifest JSON and complete `.zip` archive bytes for `model`.
/// Returns `(manifest_pretty_json, zip_bytes)`.
pub fn build_release_bundle(model: &StudioModel) -> Result<(String, Vec<u8>)> {
    let clean = model.clean_name();
    let model_json = model.to_json_pretty()?;
    let csv_name = format!("{}_DCS_IO.csv", clean);
    let csv_str = model.to_dcs_io_csv();

    let model_sha = sha256_hex(model_json.as_bytes());
    let csv_sha = sha256_hex(csv_str.as_bytes());

    let manifest_val = json!({
        "bundle_format": "authrity-release-bundle-v1",
        "controller_name": clean,
        "description": model.description,
        "exported_utc": chrono::Utc::now().to_rfc3339(),
        "model_type": "step_response",
        "dimensions": {
            "cvs": model.cvs.len(),
            "mvs": model.mvs.len(),
            "dvs": model.dvs.len(),
            "prediction_horizon": model.prediction_horizon,
            "control_horizon": model.control_horizon,
            "sample_time_sec": model.sample_time,
            "move_blocking": model.move_blocking
        },
        "files": [
            {
                "name": "model.json",
                "role": "authoritative_controller_model",
                "bytes": model_json.len(),
                "sha256": model_sha
            },
            {
                "name": csv_name,
                "role": "dcs_io_contract",
                "bytes": csv_str.len(),
                "sha256": csv_sha
            }
        ],
        "notes": "Single-source-of-truth deployment package. controller_host automatically derives and non-destructively merges OPC UA nodes from model.json on deploy."
    });

    let manifest_pretty = serde_json::to_string_pretty(&manifest_val)?;
    let zip_bytes = build_store_zip(&[
        ("model.json", model_json.as_bytes()),
        (&csv_name, csv_str.as_bytes()),
        ("manifest.json", manifest_pretty.as_bytes()),
    ]);

    Ok((manifest_pretty, zip_bytes))
}
