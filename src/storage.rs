//! Keep per-user preferences separate from regenerable Glimpse caches.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
const NAME: &str = "GlimpseCache";
const MARKER: &str = ".glimpse-cache";
const CONTENT: &[u8] = b"Glimpse cache v1\n";
const PREF: &str = "cache-location.json";

#[derive(Default, Serialize, Deserialize)]
struct Location {
    #[serde(default)]
    previous: Option<PathBuf>,
    #[serde(default)]
    limit_mib: u64,
    parent: Option<PathBuf>,
}

pub struct Storage {
    pub profile: PathBuf,
    pub cache: PathBuf,
    pub custom: Option<PathBuf>,
    pub fallback: bool,
    pub explicit: bool,
    pub pending: bool,
    pub error: Option<String>,
    pub legacy: Option<PathBuf>,
    pub previous: Option<PathBuf>,
    pub limit_mib: u64,
}
pub fn real_dir(p: &Path) -> bool {
    let Ok(m) = p.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    m.is_dir()
}
fn named(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(NAME))
}
pub fn owned_cache(p: &Path) -> bool {
    if !named(p) || !real_dir(p) {
        return false;
    }
    let m = p.join(MARKER);
    m.symlink_metadata()
        .is_ok_and(|s| s.is_file() && s.len() == CONTENT.len() as u64)
        && fs::read(m).is_ok_and(|v| v == CONTENT)
}
pub fn cache_path(parent: &Path) -> PathBuf {
    if named(parent) {
        parent.to_owned()
    } else {
        parent.join(NAME)
    }
}
fn invalid() -> io::Error {
    io::Error::other(crate::ui_text!(cache_conflict))
}
pub fn check_writable(dir: &Path) -> io::Result<()> {
    let probe = dir.join(format!(
        ".glimpse-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let f = fs::File::create_new(&probe)?;
    drop(f);
    fs::remove_file(probe)
}
fn prepare(parent: &Path) -> io::Result<PathBuf> {
    if !parent.is_absolute() || !parent.is_dir() || parent.ancestors().skip(1).any(owned_cache) {
        return Err(invalid());
    }
    let cache = cache_path(parent);
    if !cache.try_exists()? {
        fs::create_dir(&cache)?;
    }
    if !real_dir(&cache) {
        return Err(invalid());
    }
    if !owned_cache(&cache) {
        if fs::read_dir(&cache)?.next().is_some() {
            return Err(invalid());
        }
        fs::File::create_new(cache.join(MARKER))?.write_all(CONTENT)?;
    }
    for name in [
        "thumbnails",
        "index.sqlite",
        "index.sqlite-wal",
        "index.sqlite-shm",
        "index.sqlite-journal",
    ] {
        let p = cache.join(name);
        match p.symlink_metadata() {
            Ok(m)
                if if name == "thumbnails" {
                    !real_dir(&p)
                } else {
                    !m.is_file()
                } =>
            {
                return Err(invalid());
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    check_writable(&cache)?;
    if cache.join("thumbnails").exists() {
        check_writable(&cache.join("thumbnails"))?;
    }
    Ok(cache)
}
fn seed_profile(profile: &Path, legacy: &Path) -> io::Result<()> {
    fs::create_dir_all(profile)?;
    for name in ["settings.json", "favorites.json"] {
        let dest = profile.join(name);
        let src = legacy.join(name);
        if !dest.try_exists()? && src.is_file() {
            let mut input = fs::File::open(src)?;
            let mut output = fs::File::create_new(&dest)?;
            if let Err(e) = io::copy(&mut input, &mut output).and_then(|_| output.sync_all()) {
                drop(output);
                let _ = fs::remove_file(dest);
                return Err(e);
            }
        }
    }
    Ok(())
}
impl Storage {
    pub fn resolve(args: &[String]) -> io::Result<Self> {
        if let Some(path) = args
            .windows(2)
            .find(|v| v[0] == "--data-dir")
            .map(|v| PathBuf::from(&v[1]))
        {
            return Ok(Self {
                profile: path.clone(),
                cache: path,
                custom: None,
                fallback: false,
                explicit: true,
                pending: false,
                error: None,
                legacy: None,
                previous: None,
                limit_mib: 2048,
            });
        }
        #[cfg(windows)]
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        #[cfg(not(windows))]
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Library/Application Support");
        let exe = std::env::current_exe()?;
        Self::locate(&base, exe.parent().ok_or_else(invalid)?)
    }
    fn locate(base: &Path, install: &Path) -> io::Result<Self> {
        let profile = base.join("Glimpse");
        let legacy = base.join("LargeScreenMediaBrowser");
        seed_profile(&profile, &legacy)?;
        let mut error = None;
        let mut limit_mib = 2048;
        let mut previous = None;
        let custom = match fs::read(profile.join(PREF)) {
            Ok(data) => match serde_json::from_slice::<Location>(&data) {
                Ok(v) => {
                    if (128..=65536).contains(&v.limit_mib) {
                        limit_mib = v.limit_mib;
                    }
                    previous = v.previous;
                    v.parent
                }
                Err(e) => {
                    error = Some(e.to_string());
                    None
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                error = Some(e.to_string());
                None
            }
        };
        let mut fallback = false;
        let cache = prepare(custom.as_deref().unwrap_or(install)).or_else(|e| {
            fallback = true;
            error = Some(e.to_string());
            if custom.is_some()
                && let Ok(cache) = prepare(install)
            {
                return Ok(cache);
            }
            prepare(&profile)
        })?;
        Ok(Self {
            profile,
            cache,
            custom,
            fallback,
            explicit: false,
            pending: false,
            error,
            legacy: Some(legacy),
            previous,
            limit_mib,
        })
    }
    pub fn exclusions(&self) -> Vec<PathBuf> {
        let mut paths = vec![self.cache.clone()];
        if !self.explicit {
            paths.push(self.profile.clone());
            paths.extend(self.legacy.clone())
        }
        paths
    }
    pub fn choose(&mut self, parent: Option<PathBuf>) -> io::Result<()> {
        if self.explicit {
            return Err(invalid());
        }
        if let Some(p) = &parent {
            prepare(p)?;
        }
        self.persist(parent.clone(), Some(self.cache.clone()), self.limit_mib)?;
        self.previous = Some(self.cache.clone());
        self.custom = parent;
        self.pending = true;
        self.error = None;
        Ok(())
    }
    pub fn set_limit(&mut self, mib: u64) -> io::Result<()> {
        if self.explicit || !(128..=65536).contains(&mib) {
            return Err(invalid());
        }
        self.persist(self.custom.clone(), self.previous.clone(), mib)?;
        self.limit_mib = mib;
        Ok(())
    }
    fn persist(
        &self,
        parent: Option<PathBuf>,
        previous: Option<PathBuf>,
        limit_mib: u64,
    ) -> io::Result<()> {
        let data = serde_json::to_vec_pretty(&Location {
            parent,
            previous,
            limit_mib,
        })?;
        let tmp = self
            .profile
            .join(format!(".location-{}.tmp", std::process::id()));
        let mut f = fs::File::create_new(&tmp)?;
        let res = f.write_all(&data).and_then(|_| f.sync_all());
        drop(f);
        if let Err(e) = res.and_then(|_| fs::rename(&tmp, self.profile.join(PREF))) {
            let _ = fs::remove_file(tmp);
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (PathBuf, PathBuf) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "storage-owned-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let exe = base.join("app");
        fs::create_dir_all(&exe).unwrap();
        (base, exe)
    }
    #[test]
    fn install_default_and_old_preferences_are_preserved() {
        let (base, exe) = fixture();
        let old = base.join("LargeScreenMediaBrowser");
        fs::create_dir(&old).unwrap();
        for name in ["favorites.json", "settings.json", "index.sqlite"] {
            fs::write(old.join(name), b"legacy").unwrap();
        }
        let s = Storage::locate(&base, &exe).unwrap();
        assert_eq!(s.cache, exe.join(NAME));
        assert!(owned_cache(&s.cache));
        assert_eq!(
            fs::read(s.profile.join("favorites.json")).unwrap(),
            b"legacy"
        );
        assert!(!s.cache.join("index.sqlite").exists());
        fs::write(s.profile.join("settings.json"), b"new").unwrap();
        let again = Storage::locate(&base, &exe).unwrap();
        assert_eq!(
            fs::read(again.profile.join("settings.json")).unwrap(),
            b"new"
        );
        assert_eq!(fs::read(old.join("settings.json")).unwrap(), b"legacy");
        assert!(again.exclusions().contains(&old));
    }
    #[test]
    fn choose_restart_fallback_and_reset() {
        let (base, exe) = fixture();
        let other = base.join("local disk 2");
        fs::create_dir(&other).unwrap();
        let mut s = Storage::locate(&base, &exe).unwrap();
        s.set_limit(512).unwrap();
        s.choose(Some(other.clone())).unwrap();
        assert_eq!(s.cache, exe.join(NAME));
        assert!(s.pending);
        let mut s = Storage::locate(&base, &exe).unwrap();
        assert_eq!(s.cache, other.join(NAME));
        assert_eq!(s.limit_mib, 512);
        assert_eq!(s.previous.as_ref(), Some(&exe.join(NAME)));
        s.choose(Some(s.cache.clone())).unwrap();
        assert_eq!(Storage::locate(&base, &exe).unwrap().cache, s.cache);
        let second = base.join("missing");
        fs::write(
            s.profile.join(PREF),
            serde_json::to_vec(&Location {
                parent: Some(second.clone()),
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let mut s = Storage::locate(&base, &exe).unwrap();
        assert_eq!(s.cache, exe.join(NAME));
        assert!(s.fallback);
        assert!(!second.exists());
        s.choose(None).unwrap();
        let s = Storage::locate(&base, &exe).unwrap();
        assert!(!s.fallback && s.custom.is_none());
    }
    #[test]
    fn non_cache_content_is_never_adopted() {
        let (base, exe) = fixture();
        let foreign = exe.join(NAME);
        fs::create_dir(&foreign).unwrap();
        let data = foreign.join("index.sqlite");
        fs::write(&data, b"unrelated").unwrap();
        let mut s = Storage::locate(&base, &exe).unwrap();
        assert!(s.fallback);
        assert_eq!(s.cache, s.profile.join(NAME));
        assert!(s.choose(Some(exe)).is_err());
        assert_eq!(fs::read(data).unwrap(), b"unrelated");
        assert!(!owned_cache(&foreign));
    }
    #[test]
    fn explicit_directory_never_uses_profile() {
        let s = Storage::resolve(&[
            "test".into(),
            "--data-dir".into(),
            "isolated-fixture".into(),
        ])
        .unwrap();
        assert!(s.explicit && s.profile == s.cache && s.exclusions().len() == 1);
    }
}
