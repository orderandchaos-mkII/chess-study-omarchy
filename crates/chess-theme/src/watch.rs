//! Live theme reloader watching active Omarchy `colors.toml` (handling symlink
//! swaps by `omarchy-theme-set` cleanly) plus Unix `SIGUSR1` notifications.

use crate::{OmarchyPalette, ThemeSource, load_active_theme, load_from_dir};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};

type Stamp = Option<(Option<PathBuf>, Option<SystemTime>, u64, bool)>;

fn dir_stamp(dir: &Path) -> Stamp {
    let colors = dir.join("colors.toml");
    let meta = std::fs::metadata(&colors).ok()?;
    let canonical = std::fs::canonicalize(&colors).ok();
    let light = dir.join("light.mode").exists();
    Some((canonical, meta.modified().ok(), meta.len(), light))
}

fn active_stamp() -> Stamp {
    for (dir, _) in crate::candidate_theme_dirs() {
        if let Some(stamp) = dir_stamp(&dir) {
            return Some(stamp);
        }
    }
    None
}

/// Watches an Omarchy theme directory (or default search paths) and emits a new
/// `OmarchyPalette` whenever `colors.toml`, `light.mode`, the theme symlink, or
/// a Unix `SIGUSR1` triggers a change.
pub struct ThemeWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    #[cfg(unix)]
    sig_id: Option<signal_hook_registry::SigId>,
    rx: Receiver<OmarchyPalette>,
}

impl ThemeWatcher {
    /// Starts watching default Omarchy theme locations (`$OMARCHY_THEME_DIR`,
    /// `~/.config/omarchy/current/theme`, `~/.local/state/omarchy/current/theme`)
    /// plus Unix `SIGUSR1`.
    pub fn spawn_default(poll_interval: Duration) -> Result<Self, String> {
        Self::spawn_inner(None, poll_interval, true)
    }

    /// Starts watching an explicit theme directory (useful for testing and
    /// isolated setups). Set `listen_sigusr1` to `false` when running parallel tests.
    pub fn spawn_dir(
        dir: PathBuf,
        poll_interval: Duration,
        listen_sigusr1: bool,
    ) -> Result<Self, String> {
        Self::spawn_inner(Some(dir), poll_interval, listen_sigusr1)
    }

    fn spawn_inner(
        explicit_dir: Option<PathBuf>,
        poll_interval: Duration,
        listen_sigusr1: bool,
    ) -> Result<Self, String> {
        let interval = poll_interval.max(Duration::from_millis(25));
        let stop = Arc::new(AtomicBool::new(false));
        let sig_flag = Arc::new(AtomicBool::new(false));

        #[cfg(unix)]
        let sig_id = if listen_sigusr1 {
            let flag = Arc::clone(&sig_flag);
            let id = unsafe {
                signal_hook_registry::register(libc::SIGUSR1, move || {
                    flag.store(true, Ordering::Relaxed);
                })
            }
            .map_err(|e| format!("failed to register SIGUSR1 handler: {e}"))?;
            Some(id)
        } else {
            None
        };
        #[cfg(not(unix))]
        let _ = listen_sigusr1;

        let (tx, rx) = mpsc::channel();
        let stop_thread = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("chess-theme-watch".into())
            .spawn(move || {
                let read_now = || -> (Stamp, Option<OmarchyPalette>) {
                    if let Some(ref dir) = explicit_dir {
                        let stamp = dir_stamp(dir);
                        let palette = stamp.as_ref().and_then(|_| {
                            load_from_dir(dir, ThemeSource::CustomPath(dir.join("colors.toml")))
                                .ok()
                        });
                        (stamp, palette)
                    } else {
                        (active_stamp(), Some(load_active_theme()))
                    }
                };
                let (mut last_stamp, mut last_palette) = read_now();
                while !stop_thread.load(Ordering::Relaxed) {
                    thread::sleep(interval);
                    if stop_thread.load(Ordering::Relaxed) {
                        break;
                    }
                    let signaled = sig_flag.swap(false, Ordering::Relaxed);
                    let stamp = match explicit_dir {
                        Some(ref dir) => dir_stamp(dir),
                        None => active_stamp(),
                    };
                    if signaled || stamp != last_stamp {
                        let (_, next_palette) = read_now();
                        last_stamp = stamp;
                        if let Some(palette) = next_palette
                            && (signaled || last_palette.as_ref() != Some(&palette))
                        {
                            last_palette = Some(palette.clone());
                            if tx.send(palette).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("failed to spawn theme watcher thread: {e}"))?;

        Ok(Self {
            stop,
            handle: Some(handle),
            #[cfg(unix)]
            sig_id,
            rx,
        })
    }

    pub fn receiver(&self) -> &Receiver<OmarchyPalette> {
        &self.rx
    }

    pub fn try_recv(&self) -> Option<OmarchyPalette> {
        let mut latest = None;
        while let Ok(p) = self.rx.try_recv() {
            latest = Some(p);
        }
        latest
    }
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(unix)]
        if let Some(id) = self.sig_id.take() {
            signal_hook_registry::unregister(id);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "chess-theme-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn watcher_detects_colors_update_and_light_mode_toggle() {
        let dir = temp_dir("edit");
        std::fs::write(
            dir.join("colors.toml"),
            "background = \"#1a1b26\"\nforeground = \"#c0caf5\"\naccent = \"#7aa2f7\"\n",
        )
        .unwrap();
        let watcher = ThemeWatcher::spawn_dir(dir.clone(), Duration::from_millis(30), false)
            .expect("watcher starts");

        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(
            dir.join("colors.toml"),
            "background = \"#282828\"\nforeground = \"#ebdbb2\"\naccent = \"#d79921\"\n# extra\n",
        )
        .unwrap();
        let updated = watcher
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .expect("should emit updated palette");
        assert_eq!(updated.accent.to_hex(), "#d79921");
        assert!(!updated.is_light);

        std::fs::write(dir.join("light.mode"), "").unwrap();
        let light = watcher
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .expect("should emit light-mode update");
        assert!(light.is_light);

        drop(watcher);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn watcher_detects_omarchy_symlink_swap() {
        use std::os::unix::fs::symlink;

        let root = temp_dir("symlink");
        let t1 = root.join("tokyo");
        let t2 = root.join("gruvbox");
        std::fs::create_dir_all(&t1).unwrap();
        std::fs::create_dir_all(&t2).unwrap();
        std::fs::write(
            t1.join("colors.toml"),
            "background = \"#1a1b26\"\nforeground = \"#c0caf5\"\naccent = \"#7aa2f7\"\n",
        )
        .unwrap();
        std::fs::write(
            t2.join("colors.toml"),
            "background = \"#282828\"\nforeground = \"#ebdbb2\"\naccent = \"#fe8019\"\n",
        )
        .unwrap();
        let link = root.join("theme");
        symlink(&t1, &link).unwrap();

        let watcher = ThemeWatcher::spawn_dir(link.clone(), Duration::from_millis(30), false)
            .expect("watcher starts");
        std::thread::sleep(Duration::from_millis(50));

        // Atomic symlink swap like omarchy-theme-set.
        let tmp_link = root.join("theme.tmp");
        symlink(&t2, &tmp_link).unwrap();
        std::fs::rename(&tmp_link, &link).unwrap();

        let swapped = watcher
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .expect("should emit palette after symlink swap");
        assert_eq!(swapped.accent.to_hex(), "#fe8019");

        drop(watcher);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
