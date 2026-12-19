//! Read-only local estimate. Include the release encoder function without opening any source photo.
use image::ImageEncoder;
use std::{fs, path::PathBuf};
include!(env!("CACHE_ENCODER_RS"));
fn main() {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("LargeScreenMediaBrowser/thumbnails");
    let mut matched = 0usize;
    let mut failed = 0usize;
    let mut bytes = 0u64;
    let mut output = 0u64;
    let mut retained = 0u64;
    let mut alpha = 0usize;
    let mut pixels = 0u64;
    for e in fs::read_dir(dir).unwrap().flatten() {
        let path = e.path();
        if !e.file_type().is_ok_and(|s| s.is_file())
            || !path.extension().is_some_and(|s| s == "png")
            || !path.file_stem().is_some_and(|s| {
                s.len() == 64 && s.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
            })
        {
            continue;
        }
        let Ok(data) = fs::read(&path) else {
            failed += 1;
            continue;
        };
        let Ok(original) = image::load_from_memory_with_format(&data, image::ImageFormat::Png)
        else {
            failed += 1;
            continue;
        };
        let rgba = original.into_rgba8();
        let mut encoded = Vec::new();
        encode_thumbnail(&mut encoded, &rgba).unwrap();
        let check = image::load_from_memory_with_format(&encoded, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert!(rgba == check);
        if encoded[25] == 6 {
            alpha += 1;
        }
        matched += 1;
        bytes += data.len() as u64;
        output += encoded.len() as u64;
        retained += encoded.len().min(data.len()) as u64;
        pixels += rgba.width() as u64 * rgba.height() as u64;
    }
    assert!(matched > 0);
    println!(
        r#"{{"checked":{matched},"skipped":{failed},"with_alpha":{alpha},"pixels":{pixels},"before_bytes":{bytes},"new_encoding_bytes":{output},"smaller_only_bytes":{retained},"rgba_match":true,"read_only":true}}"#
    );
}
