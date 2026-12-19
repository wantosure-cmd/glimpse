//! Compare paired application outputs (read only).
use std::{collections::BTreeSet, fs, path::PathBuf};
fn main() {
    let roots: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    assert_eq!(roots.len(), 2);
    let mut pixels = 0u64;
    let mut paired = 0;
    let mut skipped = 0;
    let mut old = 0;
    let mut new = 0;
    for i in 0..5 {
        let dirs: Vec<_> = roots
            .iter()
            .map(|r| r.join(i.to_string()).join("thumbnails"))
            .collect();
        let names = |i: usize| {
            fs::read_dir(&dirs[i])
                .unwrap()
                .flatten()
                .filter(|f| f.path().extension().is_some_and(|x| x == "png"))
                .map(|f| f.file_name())
                .collect::<BTreeSet<_>>()
        };
        let (a, b) = (names(0), names(1));
        skipped += a.symmetric_difference(&b).count();
        for n in a.intersection(&b) {
            let (x, y) = (dirs[0].join(n), dirs[1].join(n));
            let rgba = image::open(&x).unwrap().into_rgba8();
            let after = image::open(&y).unwrap().into_rgba8();
            assert!(rgba == after, "pixel mismatch");
            assert!(
                fs::read(x.with_extension("json")).unwrap()
                    == fs::read(y.with_extension("json")).unwrap()
            );
            pixels += rgba.width() as u64 * rgba.height() as u64;
            paired += 1;
            old += x.metadata().unwrap().len();
            new += y.metadata().unwrap().len();
        }
    }
    assert!(paired > 0);
    println!(
        r#"{{"pairs":{paired},"pixels":{pixels},"unmatched":{skipped},"before_bytes":{old},"after_bytes":{new},"pixel_and_metadata_equality":true}}"#
    );
}
