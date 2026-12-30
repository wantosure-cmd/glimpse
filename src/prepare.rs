//! Latest-request-only background sorting/layout. No O(N) work in every UI frame.
use crate::{
    domain::*,
    layout::MasonryLayout,
    view::{self, MediaView, ViewSettings},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Instant,
};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct HiddenMedia {
    pub ids: HashSet<MediaId>,
    pub folders: Vec<PathBuf>,
}
impl HiddenMedia {
    pub fn hides_folder(&self, path: &std::path::Path) -> bool {
        self.folders.iter().any(|root| path.starts_with(root))
    }
}

pub struct PrepareRequest {
    pub favorites: Option<Arc<crate::favorites::Favorites>>,
    pub hidden: HiddenMedia,
    pub tree: Option<Arc<LibrarySnapshot>>,
    pub revision: u64,
    pub snapshot: Arc<LibrarySnapshot>,
    pub settings: ViewSettings,
    pub collapsed: HashSet<PathBuf>,
    pub auto_fold_empty: bool,
    pub auto_expanded: HashSet<PathBuf>,
    pub width: f32,
    pub target_width: f32,
    pub gap: f32,
    pub previous: Option<Arc<Prepared>>,
    pub reuse_view: bool,
}
struct Navigation {
    // Indexed by snapshot slot, shared across geometry-only revisions.
    positions: Vec<usize>,
    videos: Vec<usize>,
}
impl Prepared {
    pub fn position(&self, id: MediaId) -> Option<usize> {
        let index = self.navigation.positions[*self.lookup.get(&id)?];
        (index != usize::MAX).then_some(index)
    }
    /// Keep UI operations in view order without scanning the whole library for
    /// a few selections. Large selections use the existing linear traversal.
    pub fn selected_in_view<'a>(&'a self, ids: &'a HashSet<MediaId>)
        -> Box<dyn Iterator<Item = &'a MediaId> + 'a>
    {
        let sequence = &self.view.sequence;
        if ids.len() <= 64 || ids.len() <= sequence.len() / 32 {
            let mut positions: Vec<_> = ids.iter().filter_map(|id| self.position(*id)).collect();
            positions.sort_unstable();
            Box::new(positions.into_iter().map(|i| &sequence[i]))
        } else {
            Box::new(sequence.iter().filter(|id| ids.contains(id)))
        }
    }

    pub fn previous_video_before(&self, index: usize) -> Option<MediaId> {
        let videos = &self.navigation.videos;
        let slot = videos.partition_point(|&pos| pos < index).checked_sub(1)?;
        Some(self.view.sequence[videos[slot]])
    }

    pub fn next_video_after(&self, index: usize) -> Option<MediaId> {
        let videos = &self.navigation.videos;
        let slot = videos.partition_point(|&pos| pos <= index);
        videos.get(slot).map(|&pos| self.view.sequence[pos])
    }
}
pub struct Prepared {
    navigation: Arc<Navigation>,
    pub tree: Arc<PreparedTree>,
    pub revision: u64,
    pub snapshot: Arc<LibrarySnapshot>,
    pub view: Arc<MediaView>,
    pub layout: MasonryLayout,
    pub lookup: Arc<HashMap<MediaId, usize>>,
    pub media_directories: Arc<crate::media_jump::MediaDirectoryIndex>,
    pub directory_stats: Arc<HashMap<PathBuf, (Counts, u64)>>,
    pub automatic_collapsed: Arc<HashSet<PathBuf>>,
    pub effective_collapsed: HashSet<PathBuf>,
    pub build_ms: f64,
    pub needs_full_font: bool,
    pub view_reused: bool,
    settings: ViewSettings,
    hidden: HiddenMedia,
}

pub struct PreparedTree {
    pub snapshot: Arc<LibrarySnapshot>,
    pub order: Vec<usize>,
    pub children: HashMap<PathBuf, u64>,
}
impl PreparedTree {
    fn build(snapshot: Arc<LibrarySnapshot>, settings: &ViewSettings) -> Self {
        let paths = snapshot.directories.iter().map(|d| d.path.clone()).collect::<Vec<_>>();
        let order = view::directory_order(&snapshot, settings, &paths);
        let mut children = HashMap::new();
        for dir in &snapshot.directories {
            if let Some(parent) = &dir.parent {
                *children.entry(parent.clone()).or_default() += 1;
            }
        }
        Self { snapshot, order, children }
    }
}

// Dimensions, duration, errors and scan progress do not change ordering/grouping.
// Compare every input that does, on the worker; never trust generation alone.
fn same_view_inputs(a: &LibrarySnapshot, b: &LibrarySnapshot) -> bool {
    std::ptr::eq(a, b) || a.generation == b.generation
        && a.root == b.root
        && a.files.len() == b.files.len()
        && a.directories.len() == b.directories.len()
        && a.files.iter().zip(&b.files).all(|(a, b)| {
            a.id == b.id
                && a.file.path == b.file.path
                && a.file.parent == b.file.parent
                && a.file.kind == b.file.kind
                && a.file.fingerprint == b.file.fingerprint
        })
        && a.directories
            .iter()
            .zip(&b.directories)
            .all(|(a, b)| a.path == b.path && a.modified_ns == b.modified_ns && a.recursive_bytes == b.recursive_bytes)
}
#[derive(Default)]
struct State {
    pending: Option<PrepareRequest>,
    ready: Option<Arc<Prepared>>,
    stop: bool,
}
pub struct PrepareService {
    shared: Arc<(Mutex<State>, Condvar)>,
}
impl PrepareService {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        Self::new_with_completed_cache(wake, true)
    }
    pub fn new_with_completed_cache(
        wake: impl Fn() + Send + 'static,
        cache_completed: bool,
    ) -> Self {
        Self::new_with_sort_cache(wake, cache_completed, false)
    }
    pub fn new_with_sort_cache(
        wake: impl Fn() + Send + 'static,
        cache_completed: bool,
        cache_sort_keys: bool,
    ) -> Self {
        Self::new_with_group_index(wake, cache_completed, cache_sort_keys, true)
    }
    pub fn new_with_group_index(
        wake: impl Fn() + Send + 'static,
        cache_completed: bool,
        cache_sort_keys: bool,
        hash_groups: bool,
    ) -> Self {
        let shared = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let worker = shared.clone();
        thread::spawn(move || {
            // A completed view remains reusable even when a newer metadata snapshot
            // overtook its UI delivery. One shared result only, never a history.
            let mut completed: Option<Arc<Prepared>> = None;
            loop {
                let mut request = {
                    let (state, condition) = (&worker.0, &worker.1);
                    let mut state = state.lock().unwrap();
                    while state.pending.is_none() && !state.stop {
                        state = condition.wait(state).unwrap();
                    }
                    if state.stop {
                        return;
                    }
                    state.pending.take().unwrap()
                };
                let began = Instant::now();
                if let Some(favorites) = request.favorites.take() {
                    // Copy only matches on the worker, preserving the source ordering
                    // and directory metadata used by the existing layout.
                    let s = &request.snapshot;
                    request.snapshot = Arc::new(LibrarySnapshot {
                        files: s.files.iter()
                            .filter(|m| favorites.paths.contains(&m.file.path)).cloned().collect(),
                        generation: s.generation,
                        root: s.root.clone(),
                        directories: s.directories.clone(),
                        finished: s.finished,
                        errors: s.errors.clone(),
                        elapsed_ms: s.elapsed_ms,
                    });
                }
                let reusable = [request.previous.as_ref(), completed.as_ref()]
                    .into_iter()
                    .flatten()
                    .find(|previous| {
                        request.reuse_view
                            && previous.settings == request.settings
                            && previous.hidden == request.hidden
                            && same_view_inputs(&previous.snapshot, &request.snapshot)
                    });
                let filtered = (!request.hidden.ids.is_empty() || !request.hidden.folders.is_empty()).then(|| {
                    let mut snapshot = (*request.snapshot).clone();
                    snapshot.files.retain(|record| {
                        !request.hidden.ids.contains(&record.id)
                            && !request.hidden.hides_folder(&record.file.path)
                    });
                    snapshot.directories.retain(|directory| !request.hidden.hides_folder(&directory.path));
                    snapshot
                });
                let visible = filtered.as_ref().unwrap_or(&request.snapshot);
                let view = reusable
                    .map(|previous| previous.view.clone())
                    .unwrap_or_else(|| {
                        Arc::new(view::build_with_caches(
                            visible,
                            &request.settings,
                            cache_sort_keys,
                            hash_groups,
                        ))
                    });
                let automatic_collapsed = crate::empty_folders::automatic_folds(
                    visible,
                    request.auto_fold_empty,
                    &request.auto_expanded,
                );
                let mut effective_collapsed = request.collapsed.clone();
                effective_collapsed.extend(automatic_collapsed.iter().cloned());
                let lookup: Arc<HashMap<MediaId, usize>> = reusable
                    .map(|previous| previous.lookup.clone())
                    .unwrap_or_else(|| {
                        Arc::new(
                            request
                                .snapshot
                                .files
                                .iter()
                                .enumerate()
                                .map(|(i, m)| (m.id, i))
                                .collect(),
                        )
                    });
                let layout = MasonryLayout::build_indexed(
                    &request.snapshot,
                    &view,
                    request.width,
                    request.target_width,
                    &effective_collapsed,
                    request.gap,
                    request.previous.as_ref().map(|p| &p.layout),
                    &lookup,
                );
                let charset = CHARSET.get_or_init(|| {
                    include_str!("../assets/ui-charset.txt")
                        .chars()
                        .collect::<HashSet<_>>()
                });
                let needs_full_font = reusable
                    .map(|previous| previous.needs_full_font)
                    .unwrap_or_else(|| {
                        request
                            .snapshot
                            .files
                            .iter()
                            .map(|m| &m.file.path)
                            .chain(request.snapshot.directories.iter().map(|d| &d.path))
                            .any(|p| {
                                p.file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .chars()
                                    .any(|ch| (ch as u32) >= 0x2e80 && !charset.contains(&ch))
                            })
                    });
                let tree_source = request.tree.clone().unwrap_or_else(|| request.snapshot.clone());
                let tree = request.previous.as_ref().filter(|p|
                    Arc::ptr_eq(&p.tree.snapshot, &tree_source) && p.settings == request.settings)
                    .map(|p| p.tree.clone()).unwrap_or_else(||
                        Arc::new(PreparedTree::build(tree_source, &request.settings)));
                let navigation = reusable.map(|p| p.navigation.clone()).unwrap_or_else(|| {
                    let mut positions = vec![usize::MAX; request.snapshot.files.len()];
                    let mut videos = Vec::with_capacity(view.shown.videos as usize);
                    for (pos, id) in view.sequence.iter().enumerate() {
                        let slot = lookup[id];
                        positions[slot] = pos;
                        if request.snapshot.files[slot].file.kind == MediaKind::Video {
                            videos.push(pos);
                        }
                    }
                    Arc::new(Navigation { positions, videos })
                });
                let prepared = Arc::new(Prepared {
                    navigation,
                    tree,
                    directory_stats: reusable.map(|p|p.directory_stats.clone()).unwrap_or_else(||
                        Arc::new(view.groups.iter().map(|g|(g.directory.clone(),(g.counts,g.direct_folders))).collect())),
                    automatic_collapsed: Arc::new(automatic_collapsed),
                    effective_collapsed,
                    media_directories: reusable
                        .map(|p| p.media_directories.clone())
                        .unwrap_or_else(|| {
                            Arc::new(crate::media_jump::MediaDirectoryIndex::build_with_video_ids(&view, &request.snapshot.files.iter().filter(|m|m.file.kind==crate::domain::MediaKind::Video).map(|m|m.id).collect()))
                        }),
                    revision: request.revision,
                    snapshot: request.snapshot,
                    view,
                    layout,
                    lookup,
                    build_ms: began.elapsed().as_secs_f64() * 1000.,
                    needs_full_font,
                    view_reused: reusable.is_some(),
                    settings: request.settings,
                    hidden: request.hidden,
                });
                completed = (cache_completed && request.reuse_view).then(|| prepared.clone());
                let mut state = worker.0.lock().unwrap();
                if state.stop {
                    return;
                }
                if state
                    .pending
                    .as_ref()
                    .is_none_or(|next| next.revision <= prepared.revision)
                {
                    state.ready = Some(prepared);
                    drop(state);
                    wake();
                }
            }
        });
        Self { shared }
    }
    pub fn submit(&self, request: PrepareRequest) {
        self.shared.0.lock().unwrap().pending = Some(request);
        self.shared.1.notify_one();
    }
    pub fn poll(&self) -> Option<Arc<Prepared>> {
        self.shared.0.lock().unwrap().ready.take()
    }
}
static CHARSET: std::sync::OnceLock<HashSet<char>> = std::sync::OnceLock::new();
impl Drop for PrepareService {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().stop = true;
        self.shared.1.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn snapshot() -> LibrarySnapshot {
        let root = PathBuf::from("root");
        LibrarySnapshot {
            generation: 1,
            root: root.clone(),
            finished: true,
            errors: vec![],
            elapsed_ms: 0,
            files: (1..=3)
                .map(|id| MediaRecord {
                    id,
                    file: MediaFile {
                        path: root.join(format!("{id}.png")),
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
                .collect(),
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
        }
    }

    fn prepare(
        service: &PrepareService,
        snapshot: LibrarySnapshot,
        settings: ViewSettings,
        previous: Option<Arc<Prepared>>,
        revision: u64,
    ) -> Arc<Prepared> {
        service.submit(PrepareRequest {
            favorites: None,
            tree: None,
            hidden: HiddenMedia::default(),
            revision,
            snapshot: Arc::new(snapshot),
            settings,
            collapsed: HashSet::new(),
            auto_fold_empty: false,
            auto_expanded: HashSet::new(),
            width: 1000.,
            target_width: 240.,
            gap: 8.,
            previous,
            reuse_view: true,
        });
        let began = Instant::now();
        loop {
            if let Some(prepared) = service.poll() {
                assert_eq!(prepared.revision, revision);
                return prepared;
            }
            assert!(
                began.elapsed() < Duration::from_secs(5),
                "prepare worker did not return"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn navigation_tracks_sort_filter_and_video_boundaries() {
        let service = PrepareService::new(|| {});
        let mut data = snapshot();
        data.files[0].file.kind = MediaKind::Video;
        data.files[2].file.kind = MediaKind::Video;
        let mut settings = ViewSettings { descending: true, ..Default::default() };
        let all = prepare(&service, data.clone(), settings.clone(), None, 1);
        assert_eq!(all.view.sequence, [3, 2, 1]);
        let ids = HashSet::from([1,3,2,999]);
        assert_eq!(all.selected_in_view(&ids).copied().collect::<Vec<_>>(), [3,2,1]);
        assert_eq!(all.selected_in_view(&(1..=80).collect()).copied().collect::<Vec<_>>(), [3,2,1]);
        assert_eq!(all.position(3), Some(0));
        assert_eq!(all.next_video_after(0), Some(1));
        assert_eq!(all.next_video_after(2), None);
        assert_eq!(all.previous_video_before(2), Some(3));
        assert_eq!(all.previous_video_before(0), None);
        settings.filter = view::MediaFilter::Images;
        let images = prepare(&service, data, settings, Some(all), 2);
        assert_eq!(images.selected_in_view(&ids).copied().collect::<Vec<_>>(), [2]);
        assert_eq!(images.position(2), Some(0));
        assert_eq!(images.position(1), None);
        assert_eq!(images.position(-1), None);
        assert_eq!(images.next_video_after(0), None);
    }

    #[test]
    #[ignore = "Release-only lookup comparison on synthetic records"]
    fn navigation_benchmark() {
        use std::hint::black_box;
        let service = PrepareService::new(|| {});
        let mut data = snapshot();
        let template = data.files[0].clone();
        data.files = (1..=100_000).map(|id| {
            let mut r = template.clone();
            r.id = id;
            r.file.path = r.file.parent.join(format!("{id:06}.jpg"));
            r
        }).collect();
        let p = prepare(&service, data, ViewSettings::default(), None, 1);
        for indexed in [false, true] {
            let start = Instant::now();
            for n in 0..10_000 {
                let pos = 90_000 + n;
                let id = black_box(p.view.sequence[pos]);
                let actual = if indexed { p.position(id) } else {
                    p.view.sequence.iter().position(|&v| v == id)
                };
                assert_eq!(black_box(actual), Some(pos));
            }
            println!("indexed={indexed}, 10000 queries: {:?}", start.elapsed());
        }
    }

    #[test]
    fn completed_view_is_reused_without_a_ui_delivered_previous_result() {
        for cache_completed in [false, true] {
            let service = PrepareService::new_with_completed_cache(|| {}, cache_completed);
            let original = snapshot();
            let first = prepare(&service, original.clone(), ViewSettings::default(), None, 1);
            let mut newer = original;
            newer.files[0].height = Some(1200);
            newer.files[0].revision += 1;
            let second = prepare(&service, newer.clone(), ViewSettings::default(), None, 2);
            assert_eq!(second.view_reused, cache_completed);
            assert_eq!(Arc::ptr_eq(&first.view, &second.view), cache_completed);
            assert_eq!(Arc::ptr_eq(&first.directory_stats,&second.directory_stats),cache_completed);
            assert_eq!(second.directory_stats.get(&second.snapshot.root).unwrap().0.images,3);
            assert_eq!(*second.view, view::build(&newer, &ViewSettings::default()));
            assert_eq!(second.snapshot.files[0].height, Some(1200));
            assert!(second.layout.rectangles[&1].h > first.layout.rectangles[&1].h);
        }
    }
    #[test]
    fn metadata_only_prepare_reuses_ordering_but_rebuilds_real_geometry() {
        let service = PrepareService::new(|| {});
        let original = snapshot();
        let first = prepare(&service, original.clone(), ViewSettings::default(), None, 1);
        let mut changed = original;
        changed.files[0].height = Some(1200);
        changed.files[0].duration_ms = Some(9000);
        changed.files[0].revision += 1;
        changed.files[1].error = Some("test decode failure".into());
        changed.directories[0].state = ScanState::Partial;
        changed.directories[0].subtree_complete = false;
        let second = prepare(
            &service,
            changed.clone(),
            ViewSettings::default(),
            Some(first.clone()),
            2,
        );
        assert!(second.view_reused);
        assert!(Arc::ptr_eq(&first.view, &second.view));
        assert!(Arc::ptr_eq(&first.lookup, &second.lookup));
        assert!(Arc::ptr_eq(&first.navigation, &second.navigation));
        assert_eq!(
            *second.view,
            view::build(&changed, &ViewSettings::default())
        );
        assert_eq!(second.snapshot.files[0].height, Some(1200));
        assert!(second.layout.rectangles[&1].h > first.layout.rectangles[&1].h);
    }

    #[test]
    fn changed_membership_version_root_filter_or_directory_never_reuses_old_ordering() {
        let service = PrepareService::new(|| {});
        let original = snapshot();
        let first = prepare(&service, original.clone(), ViewSettings::default(), None, 1);
        for case in 0..12 {
            let mut changed = original.clone();
            let mut settings = ViewSettings::default();
            match case {
                0 => {
                    changed.files.pop();
                }
                1 => {
                    changed.files[0].file.fingerprint.modified_ns += 1;
                }
                2 => {
                    changed.files[0].file.path = PathBuf::from("root/renamed.png");
                }
                3 => {
                    changed.files[0].file.kind = MediaKind::Video;
                }
                4 => {
                    changed.generation += 1;
                }
                5 => {
                    changed.root = PathBuf::from("different-root");
                }
                6 => {
                    settings.descending = true;
                }
                7 => {
                    settings.filter = view::MediaFilter::Videos;
                }
                8 => {
                    let mut directory = changed.directories[0].clone();
                    directory.path.push("empty");
                    changed.directories.push(directory);
                }
                9 => {
                    changed.files.swap(0, 1);
                }
                10 => changed.directories[0].modified_ns = Some(123),
                11 => changed.directories[0].recursive_bytes = 123,
                _ => unreachable!(),
            }
            let prepared = prepare(
                &service,
                changed.clone(),
                settings.clone(),
                Some(first.clone()),
                case + 2,
            );
            assert!(
                !prepared.view_reused,
                "case {case} reused incompatible input"
            );
            assert!(!Arc::ptr_eq(&first.view, &prepared.view));
            assert_eq!(
                *prepared.view,
                view::build(&changed, &settings),
                "case {case}"
            );
            for (index, record) in changed.files.iter().enumerate() {
                assert_eq!(prepared.lookup[&record.id], index);
            }
        }
    }
}
