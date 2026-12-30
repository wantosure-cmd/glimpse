//! Bounded read-only OS-cache warming. One lazy worker, one latest pending file.
//! No second player, retained media buffers, writes or whole-video downloads.
use crate::domain::Fingerprint;
use serde::Serialize;
use std::{
    collections::VecDeque,
    fs::File,
    time::{Duration, Instant},
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    thread,
};

#[derive(Clone, PartialEq)]
struct Request {
    path: PathBuf,
    version: Fingerprint,
    head: u64,
    tail: u64,
}
#[derive(Clone, Default, Serialize)]
pub struct Status {
    pub path: Option<PathBuf>,
    /// Bytes actually read by this completed request.
    pub bytes: u64,
    /// Previously warmed range skipped after checking the current fingerprint.
    pub reused_bytes: u64,
    pub busy: bool,
    pub error: Option<String>,
}
#[derive(Default)]
struct State {
    epoch: u64,
    stop: bool,
    pending: Option<Request>,
    last: Option<Request>,
    status: Status,
}
pub struct VideoPrefetch {
    shared: Arc<(Mutex<State>, Condvar)>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Default for VideoPrefetch {
    fn default() -> Self {
        Self {
            shared: Arc::new((Mutex::new(State::default()), Condvar::new())),
            worker: None,
        }
    }
}
impl VideoPrefetch {
    pub fn request(
        &mut self,
        path: PathBuf,
        version: Fingerprint,
        virtual_drive: bool,
        wake: impl Fn() + Send + 'static,
    ) {
        let request = Request {
            path,
            version,
            head: if virtual_drive {
                512 * 1024
            } else {
                4 * 1024 * 1024
            },
            tail: if virtual_drive {
                128 * 1024
            } else {
                512 * 1024
            },
        };
        self.enqueue(request, wake);
    }

    pub fn preview(&mut self, path: PathBuf, version: Fingerprint, wake: impl Fn() + Send + 'static) {
        self.enqueue(Request { path, version, head: 384 * 1024, tail: 128 * 1024 }, wake);
    }

    fn enqueue(&mut self, request: Request, wake: impl Fn() + Send + 'static) {
        let mut state = self.shared.0.lock().unwrap();
        if state.last.as_ref() == Some(&request) {
            return;
        }
        state.epoch = state.epoch.wrapping_add(1);
        state.status.path = Some(request.path.clone());
        state.status.bytes = 0;
        state.status.reused_bytes = 0;
        state.status.error = None;
        state.last = Some(request.clone());
        state.pending = Some(request);
        drop(state);
        if self.worker.is_none() {
            let shared = self.shared.clone();
            self.worker = Some(thread::spawn(move || {
                let mut recent = RecentReads::default();
                loop {
                    let (request, epoch) = {
                        let mut state = shared.0.lock().unwrap();
                        while state.pending.is_none() && !state.stop {
                            state = shared.1.wait(state).unwrap();
                        }
                        if state.stop {
                            return;
                        }
                        state.status.busy = true;
                        (state.pending.take().unwrap(), state.epoch)
                    };
                    let valid = || {
                        let state = shared.0.lock().unwrap();
                        !state.stop && state.epoch == epoch
                    };
                    let result = warm_checked(&request, valid, &mut recent);
                    let mut state = shared.0.lock().unwrap();
                    state.status.busy = false;
                    if state.epoch == epoch {
                        match result {
                            Ok((bytes, reused)) => {
                                state.status.bytes = bytes;
                                state.status.reused_bytes = reused;
                            }
                            Err(e) => state.status.error = Some(e.to_string()),
                        }
                    }
                    drop(state);
                    wake();
                }
            }));
        }
        self.shared.1.notify_one();
    }
    pub fn cancel(&self) {
        let mut state = self.shared.0.lock().unwrap();
        state.epoch = state.epoch.wrapping_add(1);
        state.pending = None;
        state.last = None;
        state.status.path = None;
        state.status.bytes = 0;
        state.status.reused_bytes = 0;
        state.status.error = None;
    }
    pub fn idle(&self) -> bool {
        let state = self.shared.0.lock().unwrap();
        !state.status.busy && state.pending.is_none()
    }
    pub fn status(&self) -> Status {
        self.shared.0.lock().unwrap().status.clone()
    }
}
impl Drop for VideoPrefetch {
    fn drop(&mut self) {
        self.cancel();
        self.shared.0.lock().unwrap().stop = true;
        self.shared.1.notify_one();
        // Detach rather than freeze application exit on a blocked cloud filesystem read.
    }
}
// Get both container headers into the OS cache first. A quick switch can
// cancel the remaining payload without missing the MP4 index at the end.
fn ranges(length: u64, head: u64, tail: u64) -> [(u64, u64); 3] {
    let head = length.min(head);
    let tail_start = length.saturating_sub(tail).max(head);
    let prefix = head.min(256 * 1024);
    [(0, prefix), (tail_start, length - tail_start), (prefix, head - prefix)]
}
// Only remember complete local detail reads, never buffers or file handles.
// The deadline is measured from the actual read, never extended by a hit.
#[derive(Default)]
struct RecentReads(VecDeque<(Request, Instant)>);

impl RecentReads {
    fn contains(&mut self, request: &Request, now: Instant) -> bool {
        self.0.retain(|(_, at)| now.saturating_duration_since(*at) < Duration::from_secs(12));
        self.0.iter().any(|(old, _)| old == request)
    }

    fn remember(&mut self, request: &Request, now: Instant) {
        if self.0.len() == 6 {
            self.0.pop_front();
        }
        self.0.push_back((request.clone(), now));
    }
}

#[cfg(test)]
fn warm(request: &Request, valid: impl Fn() -> bool) -> std::io::Result<u64> {
    warm_checked(request, valid, &mut RecentReads::default()).map(|(bytes, _)| bytes)
}

fn warm_checked(
    request: &Request,
    valid: impl Fn() -> bool,
    recent: &mut RecentReads,
) -> std::io::Result<(u64, u64)> {
    if !valid() {
        return Ok((0, 0));
    }
    let path = crate::media_path::resolve_read(&request.path)?;
    let version = Fingerprint::read(&path).map_err(std::io::Error::other)?;
    if version != request.version {
        return Ok((0, 0));
    }
    let local_detail = request.head == 4 * 1024 * 1024;
    let expected = version.bytes.min(request.head + request.tail);
    if local_detail && recent.contains(request, Instant::now()) && valid() {
        return Ok((0, expected));
    }
    let mut file = File::open(&path)?;
    let length = version.bytes;
    let mut buffer = [0u8; 64 * 1024];
    let mut count = 0;
    for (offset, mut remaining) in ranges(length, request.head, request.tail) {
        if remaining == 0 { continue; }
        if !valid() {
            return Ok((0, 0));
        }
        file.seek(SeekFrom::Start(offset))?;
        while remaining > 0 && valid() {
            let wanted = remaining.min(buffer.len() as u64) as usize;
            let got = file.read(&mut buffer[..wanted])?;
            if got == 0 {
                break;
            }
            remaining -= got as u64;
            count += got as u64;
        }
    }
    drop(file);
    if !valid() || Fingerprint::read(&path).map_err(std::io::Error::other)? != version {
        return Ok((0, 0));
    }
    if local_detail && count == expected && count != 0 {
        recent.remember(request, Instant::now());
    }
    Ok((count, 0))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_reads_expire_without_refresh_and_stay_bounded() {
        let mut recent = RecentReads::default();
        let now = Instant::now();
        let mut r = Request {
            path: "a.mp4".into(), version: Fingerprint { bytes: 90, modified_ns: 1 },
            head: 4 * 1024 * 1024, tail: 512 * 1024,
        };
        recent.remember(&r, now);
        assert!(recent.contains(&r, now + Duration::from_secs(11)));
        assert!(!recent.contains(&r, now + Duration::from_secs(12)));
        for i in 0..10 {
            r.version.modified_ns = i;
            recent.remember(&r, now);
        }
        assert_eq!(recent.0.len(), 6);
        r.version.modified_ns = 0;
        assert!(!recent.contains(&r, now));
        r.version.modified_ns = 9;
        assert!(recent.contains(&r, now));
        r.path = "b.mp4".into();
        assert!(!recent.contains(&r, now));
    }

    #[test]
    fn index_is_early_and_reads_do_not_overlap() {
        let k = 1024;
        assert_eq!(ranges(8192*k, 4096*k, 512*k), [(0,256*k),(7680*k,512*k),(256*k,3840*k)]);
        for size in [0, 42, 256*k, 4096*k, 4352*k, 8192*k] {
            let spans = ranges(size, 4096*k, 512*k);
            assert_eq!(spans.iter().map(|(_,len)| len).sum::<u64>(), size.min(4608*k));
            assert!(spans.iter().all(|(start,len)| start+len <= size));
            assert!(spans[2].0 + spans[2].1 <= spans[1].0);
        }
    }
    #[test]
    fn bounded_head_tail_cancellation_and_stale_version_are_read_only() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "prefetch-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("generated.bin");
        let file = File::create(&path).unwrap();
        file.set_len(9 * 1024 * 1024).unwrap();
        drop(file);
        let version = Fingerprint::read(&path).unwrap();
        use sha2::Digest;
        let before = sha2::Sha256::digest(std::fs::read(&path).unwrap());
        let request = Request {
            path: path.clone(),
            version: version.clone(),
            head: 4 * 1024 * 1024,
            tail: 512 * 1024,
        };
        assert_eq!(
            warm(&request, || true).unwrap(),
            4 * 1024 * 1024 + 512 * 1024
        );
        assert_eq!(warm(&request, || false).unwrap(), 0);
        let mut stale = request.clone();
        stale.version.bytes += 1;
        assert_eq!(warm(&stale, || true).unwrap(), 0);
        assert_eq!(Fingerprint::read(&path).unwrap(), version);
        let mut service = VideoPrefetch::default();
        let (tx, rx) = std::sync::mpsc::channel();
        service.request(path.clone(), version.clone(), false, move || {
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(service.idle());
        assert_eq!(service.status().bytes, 4 * 1024 * 1024 + 512 * 1024);
        assert_eq!(
            sha2::Sha256::digest(std::fs::read(&request.path).unwrap()),
            before
        );
        service.cancel();
        assert!(service.status().path.is_none());
        // The worker keeps its first wake callback, as in the app. Poll the
        // service directly for subsequent completions.
        service.request(path.clone(), version.clone(), false, || {});
        let wait = || {
            let start = Instant::now();
            while !service.idle() {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(1));
            }
        };
        wait();
        assert_eq!(service.status().bytes, 0);
        assert_eq!(service.status().reused_bytes, 4608 * 1024);
        service.cancel();
        assert_eq!(service.status().reused_bytes, 0);
        let mut recent = RecentReads::default();
        recent.remember(&request, Instant::now());
        let remote = Request { head: 512 * 1024, tail: 128 * 1024, ..request.clone() };
        assert_eq!(warm_checked(&remote, || true, &mut recent).unwrap(), (640 * 1024, 0));
        let changed = File::options().write(true).open(&path).unwrap();
        changed.set_len(1024).unwrap();
        drop(changed);
        assert_eq!(warm_checked(&request, || true, &mut recent).unwrap(), (0, 0));
        let updated = Request { version: Fingerprint::read(&path).unwrap(), ..request };
        assert_eq!(warm_checked(&updated, || true, &mut recent).unwrap(), (1024, 0));
    }
}
