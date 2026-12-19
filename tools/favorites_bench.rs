use media_browser::domain::*;
use std::{
    collections::{HashMap, HashSet},
    hint::black_box,
    path::PathBuf,
    time::Instant,
};
fn main() {
    let root = PathBuf::from(r"D:\generated\example\camera");
    let mut files = vec![];
    let mut fav = HashSet::new();
    let mut lookup = HashMap::new();
    for i in 0..100000i64 {
        let parent = root.join(format!("2026-{:02}", i % 12 + 1));
        let path = parent.join(format!("IMG_{i:07}.jpg"));
        if i % 100 == 0 {
            fav.insert(path.clone());
        }
        lookup.insert(i, files.len());
        files.push(MediaRecord {
            id: i,
            file: MediaFile {
                path,
                parent,
                kind: MediaKind::Image,
                fingerprint: Fingerprint {
                    bytes: 1024,
                    modified_ns: i,
                },
            },
            width: Some(8000),
            height: Some(6000),
            duration_ms: None,
            revision: 1,
            error: None,
        });
    }
    let s = LibrarySnapshot {
        generation: 1,
        root,
        files,
        directories: Vec::new(),
        finished: true,
        errors: vec![],
        elapsed_ms: 0,
    };
    let seq: Vec<_> = s.files.iter().map(|r| r.id).collect();
    let mut rows = vec![vec![]; 4];
    for i in 0..13 {
        for j in 0..4 {
            let k = (i + j) % 4;
            let t = Instant::now();
            let reps = if k == 3 {
                10000
            } else if k == 2 {
                50
            } else {
                1
            };
            for _ in 0..reps {
                match k {
                    0 => {
                        let mut f = s.clone();
                        f.files.retain(|r| fav.contains(&r.file.path));
                        assert_eq!(black_box(&f).files.len(), 1000);
                    }
                    1 => {
                        let f: Vec<_> = s
                            .files
                            .iter()
                            .filter(|r| fav.contains(&r.file.path))
                            .cloned()
                            .collect();
                        assert_eq!(black_box(&f).len(), 1000);
                    }
                    2 => {
                        let id = black_box(99999);
                        let v: Vec<_> = seq
                            .iter()
                            .filter(|r| **r == id)
                            .map(|r| s.files[lookup[r]].file.path.clone())
                            .collect();
                        assert_eq!(black_box(v).len(), 1);
                    }
                    _ => {
                        let id = black_box(99999);
                        let v: Vec<_> = lookup
                            .get(&id)
                            .map(|n| s.files[*n].file.path.clone())
                            .into_iter()
                            .collect();
                        assert_eq!(black_box(v).len(), 1);
                    }
                }
            }
            if i >= 2 {
                rows[k].push(t.elapsed().as_secs_f64() * 1e6 / reps as f64);
            }
        }
    }
    for (label, mut v) in [
        "clone-all-then-filter",
        "filter-then-clone",
        "detail-scan",
        "detail-index",
    ]
    .into_iter()
    .zip(rows)
    {
        v.sort_by(f64::total_cmp);
        println!("{label} median {:.3} us", v[5]);
    }
    println!(
        "record bytes = {}, records={}, favorites={}",
        std::mem::size_of::<MediaRecord>(),
        seq.len(),
        fav.len()
    );
}
