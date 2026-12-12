import hashlib
import os
import subprocess
import tempfile

import imagecodecs
import numpy as np

OUT = os.path.dirname(os.path.abspath(__file__))

RUST = r"""
use std::io::Write;
fn emit(dir: &std::path::Path, name: &str, data: &[u8]) {
    std::fs::write(dir.join(name), data).unwrap();
    println!("{name} {}", data.len());
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&args[1]);
    let gray16: Vec<u8> = (0..24u16).flat_map(|i| (1000 + i * 257).to_le_bytes()).collect();
    let enc = oxideav_mjpeg::encoder::encode_lossless_jpeg_grayscale(6, 4, &gray16, 12, 16, 1).unwrap();
    emit(dir, "czi-lossless-gray16.jpg", &enc);
    emit(dir, "czi-lossless-gray16.raw", &gray16);
    let gray8: Vec<u8> = (0..24u8).map(|i| i.wrapping_mul(37).wrapping_add(11)).collect();
    let enc8 = oxideav_mjpeg::encoder::encode_lossless_jpeg_grayscale(6, 4, &gray8, 6, 8, 1).unwrap();
    emit(dir, "czi-lossless-gray8.jpg", &enc8);
    emit(dir, "czi-lossless-gray8.raw", &gray8);
    let mut planes: [Vec<u8>; 3] = Default::default();
    for i in 0..6u16 {
        planes[0].extend_from_slice(&(10 + i).to_le_bytes());
        planes[1].extend_from_slice(&(1000 + i * 10).to_le_bytes());
        planes[2].extend_from_slice(&(5000 + i * 100).to_le_bytes());
    }
    let references: [&[u8]; 3] = [&planes[0], &planes[1], &planes[2]];
    let enc_bgr = oxideav_mjpeg::encoder::encode_lossless_jpeg_rgb(3, 2, references, [6, 6, 6], 16, 1).unwrap();
    emit(dir, "czi-lossless-bgr48.jpg", &enc_bgr);
    let mut raw = Vec::new();
    for i in 0..6 {
        raw.extend_from_slice(&planes[0][i * 2..i * 2 + 2]);
        raw.extend_from_slice(&planes[1][i * 2..i * 2 + 2]);
        raw.extend_from_slice(&planes[2][i * 2..i * 2 + 2]);
    }
    emit(dir, "czi-lossless-bgr48.raw", &raw);
    let _ = std::io::stdout().flush();
}
"""

CARGO = """
[package]
name = "grana-czi-fixtures"
version = "0.0.0"
edition = "2021"

[dependencies]
oxideav-mjpeg = { version = "0.1.16", default-features = false }
"""


def emit(name, data):
    path = os.path.join(OUT, name)
    with open(path, "wb") as f:
        f.write(data)
    print(name, len(data), hashlib.sha256(data).hexdigest())


def generate():
    with tempfile.TemporaryDirectory() as tmp:
        src = os.path.join(tmp, "src")
        os.makedirs(src)
        with open(os.path.join(tmp, "Cargo.toml"), "w") as f:
            f.write(CARGO)
        with open(os.path.join(src, "main.rs"), "w") as f:
            f.write(RUST)
        subprocess.run(
            ["cargo", "run", "--release", "--quiet", "--manifest-path",
             os.path.join(tmp, "Cargo.toml"), "--", tmp],
            check=True,
        )
        for name in sorted(os.listdir(tmp)):
            if name.startswith("czi-lossless-"):
                with open(os.path.join(tmp, name), "rb") as f:
                    emit(name, f.read())


def verify():
    cases = [
        ("czi-lossless-gray16", "uint16"),
        ("czi-lossless-gray8", "uint8"),
        ("czi-lossless-bgr48", "uint16"),
    ]
    for name, dtype in cases:
        with open(os.path.join(OUT, name + ".jpg"), "rb") as f:
            encoded = f.read()
        with open(os.path.join(OUT, name + ".raw"), "rb") as f:
            raw = f.read()
        decoded = imagecodecs.jpegsof3_decode(encoded)
        assert decoded.dtype == np.dtype(dtype), (name, decoded.dtype)
        assert decoded.tobytes() == raw, name


generate()
verify()
print("done")
