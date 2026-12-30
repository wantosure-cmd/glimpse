//! Read-only path resolution for virtual filesystems without GetFinalPathName support.
use std::{
    io,
    path::{Path, PathBuf},
};

pub fn resolve_read(path: &Path) -> io::Result<PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(error) => {
            #[cfg(windows)]
            if matches!(error.raw_os_error(), Some(1 | 50 | 1005)) {
                // CloudDrive2 can enumerate/stat/open a path while final-path lookup
                // reports ERROR_UNRECOGNIZED_VOLUME. Never apply this to deletion.
                let path = std::path::absolute(path)?;
                let metadata = std::fs::symlink_metadata(&path)?;
                if !metadata.file_type().is_symlink() {
                    return Ok(path);
                }
            }
            Err(error)
        }
    }
}

/// Scanner outputs canonical verbatim paths on Windows except the virtual-volume fallback.
pub fn virtual_hint(path: &Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    cfg!(windows)
        && path.is_absolute()
        && (text.starts_with(r"\\?\UNC\")
            || (text.starts_with(r"\\") && !text.starts_with(r"\\?\"))
            || !text.starts_with(r"\\?\"))
}

/// Network MP4s can contain hundreds of fragments. Let the demuxer index
/// on demand rather than scanning the entire remote file before playback.
/// This is path classification only; never perform source IO on the UI thread.
pub fn network_mp4(path: &Path) -> bool {
    virtual_hint(path) && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn lazy_index_policy_is_limited_to_network_mp4() {
        use super::*;
        assert!(network_mp4(Path::new(r"\\?\UNC\server\share\camera.MP4")));
        assert!(network_mp4(Path::new(r"U:\camera.mp4")));
        assert!(!network_mp4(Path::new(r"\\?\C:\camera.mp4")));
        assert!(!network_mp4(Path::new(r"\\server\share\camera.mkv")));
        assert!(!network_mp4(Path::new("camera.mp4")));
    }
    #[test]
    fn unc_paths_use_network_budget_including_verbatim_prefix() {
        use super::*;
        assert!(virtual_hint(Path::new(r"\\server\share\media")));
        assert!(virtual_hint(Path::new(r"\\?\UNC\server\share\media")));
        assert!(!virtual_hint(Path::new(r"\\?\C:\media")));
        assert!(!virtual_hint(Path::new("relative")));
    }
}
