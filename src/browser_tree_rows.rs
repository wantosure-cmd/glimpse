//! Fixed-height directory rows. The common unfiltered view borrows the worker's
//! preorder directly. Retain indices only when folds or pending trash hide rows.
use super::*;
use media_browser::prepare::PreparedTree;
use std::sync::Weak;

pub(super) struct Filtered {
    tree: Weak<PreparedTree>,
    automatic: Weak<HashSet<PathBuf>>,
    revealed: Option<PathBuf>,
    pending: Vec<PathBuf>,
    removing: Vec<PathBuf>,
    rows: Arc<Vec<usize>>,
}

fn filtered_indices(
    tree: &PreparedTree,
    revealed: Option<&Path>,
    collapsed: impl Fn(&Path) -> bool,
    hidden: impl Fn(&Path) -> bool,
) -> Vec<usize> {
    tree.order.iter().copied().filter(|&index| {
        let path = &tree.snapshot.directories[index].path;
        !hidden(path) && !path.ancestors().skip(1).any(|p| {
            collapsed(p) && !revealed.is_some_and(|c| c.starts_with(p))
        })
    }).collect()
}

impl Browser {
    pub(super) fn filtered_tree_rows(
        &mut self, tree: &Arc<PreparedTree>, current: Option<&Path>,
    ) -> Option<Arc<Vec<usize>>> {
        let (pending, removing) = self.hidden_tree_roots();
        if self.tree_collapsed.is_empty() && self.automatic_collapsed.is_empty()
            && pending.is_empty() && removing.is_empty()
        {
            self.tree_rows = None;
            return None;
        }
        // Scrolling between open folders doesn't change any visible rows.
        let revealed = current.and_then(|path| path.ancestors().find(|p| self.tree_folder_collapsed(p)));
        if let Some(cache) = &self.tree_rows
            && cache.tree.as_ptr() == Arc::as_ptr(tree)
            && cache.automatic.as_ptr() == Arc::as_ptr(&self.automatic_collapsed)
            && cache.revealed.as_deref() == revealed
            && cache.pending == pending && cache.removing == removing
        {
            return Some(cache.rows.clone());
        }
        let rows = Arc::new(filtered_indices(tree, revealed,
            |p| self.tree_folder_collapsed(p), |p| self.trash_hides_folder(p)));
        self.tree_rows = Some(Filtered {
            tree: Arc::downgrade(tree),
            automatic: Arc::downgrade(&self.automatic_collapsed),
            revealed: revealed.map(Path::to_owned),
            pending: pending.to_vec(),
            removing: removing.to_vec(),
            rows: rows.clone(),
        });
        Some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use media_browser::domain::{DirectoryRecord, ScanState};
    #[test]
    fn filtered_tree_keeps_order_reveals_current_branch_and_hides_trash() {
        let dirs = ["root", "root/a", "root/a/child", "root/b", "root/b/child"];
        let directories = dirs.iter().map(|s| DirectoryRecord {
            path: PathBuf::from(s), parent: Path::new(s).parent().map(Path::to_owned),
            recursive_bytes: 0, direct: Default::default(), recursive: Default::default(),
            state: ScanState::Complete, subtree_complete: true, modified_ns: None,
        }).collect();
        let tree = PreparedTree {
            order: vec![0, 3, 4, 1, 2], children: HashMap::new(),
            snapshot: Arc::new(media_browser::domain::LibrarySnapshot {
                root: "root".into(), generation: 1, directories, files: vec![],
                finished: true, errors: vec![], elapsed_ms: 0,
            }),
        };
        let folded = |p: &Path| p == Path::new("root/a") || p == Path::new("root/b");
        assert_eq!(filtered_indices(&tree, None, folded, |_| false), [0, 3, 1]);
        assert_eq!(filtered_indices(&tree, Some(Path::new("root/b")), folded, |_| false), [0, 3, 4, 1]);
        assert_eq!(filtered_indices(&tree, None, |_| false, |p| p.starts_with("root/b")), [0, 1, 2]);
    }
}
