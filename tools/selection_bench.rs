//! Compare actual ordered selection with the former full-view filter.
use media_browser::{domain::*, prepare::*};
use std::{
    collections::HashSet,
    hint::black_box,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
fn main() {
    let root = PathBuf::from("generated");
    let files = (1..=100_000i64)
        .map(|id| MediaRecord {
            id,
            file: MediaFile {
                path: root.join(format!("{id:06}.png")),
                parent: root.clone(),
                kind: MediaKind::Image,
                fingerprint: Fingerprint {
                    bytes: 100,
                    modified_ns: 1,
                },
            },
            width: Some(400),
            height: Some(300),
            duration_ms: None,
            revision: 0,
            error: None,
        })
        .collect();
    let snapshot = LibrarySnapshot {
        generation: 1,
        root: root.clone(),
        finished: true,
        errors: vec![],
        elapsed_ms: 0,
        files,
        directories: vec![DirectoryRecord {
            path: root,
            modified_ns: None,
            recursive_bytes: 0,
            parent: None,
            direct: Counts::default(),
            recursive: Counts::default(),
            state: ScanState::Complete,
            subtree_complete: true,
        }],
    };
    let service = PrepareService::new(|| {});
    service.submit(PrepareRequest {
        favorites: None,
        tree: None,
        hidden: HiddenMedia::default(),
        revision: 1,
        snapshot: Arc::new(snapshot),
        settings: Default::default(),
        collapsed: HashSet::new(),
        auto_fold_empty: false,
        auto_expanded: HashSet::new(),
        width: 1000.,
        target_width: 240.,
        gap: 8.,
        previous: None,
        reuse_view: true,
    });
    let start = Instant::now();
    let p = loop {
        if let Some(p) = service.poll() {
            break p;
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(p.view.sequence.len(), 100000);
    for n in [1, 10, 1000, 100000] {
        let ids = (0..n)
            .map(|i| p.view.sequence[i * (100000 / n)])
            .collect::<HashSet<_>>();
        let run = |indexed: bool| {
            if indexed {
                p.selected_in_view(black_box(&ids))
                    .copied()
                    .collect::<Vec<_>>()
            } else {
                p.view
                    .sequence
                    .iter()
                    .filter(|id| black_box(&ids).contains(id))
                    .copied()
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(run(false), run(true));
        let mut times = [Vec::new(), Vec::new()];
        for i in 0..23 {
            for j in 0..2 {
                let k = (i + j) % 2;
                let reps = if k == 1 && n < 1000 { 1000 } else { 1 };
                let t = Instant::now();
                for _ in 0..reps {
                    black_box(run(k == 1));
                }
                if i >= 2 {
                    times[k].push(t.elapsed().as_secs_f64() * 1e6 / reps as f64)
                }
            }
        }
        for v in &mut times {
            v.sort_by(f64::total_cmp);
        }
        println!(
            "records=100000 selected={n} median_us_before={:.3} median_us_after={:.3} identical=true",
            times[0][10], times[1][10]
        );
    }
}
