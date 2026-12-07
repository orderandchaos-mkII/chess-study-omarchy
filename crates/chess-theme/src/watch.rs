//! Live theme reloader watching active Omarchy `colors.toml` (handling symlink
//! swaps by `omarchy-theme-set` cleanly) plus Unix `SIGUSR1` notifications.

use crate::{OmarchyPalette, ThemeSource, load_from_dir};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    canonical: Option<PathBuf>,
    modified: Option<SystemTime>,
    len: u64,
    light: bool,
    generation: Option<String>,
    #[cfg(unix)]
    dev_ino: (u64, u64),
}

type Stamp = Option<FileStamp>;

fn dir_stamp(dir: &Path) -> Stamp {
    let colors = dir.join("colors.toml");
    let meta = std::fs::metadata(&colors).ok()?;
    let canonical = std::fs::canonicalize(&colors).ok();
    let light = dir.join("light.mode").exists();
    let generation = dir
        .parent()
        .and_then(|p| std::fs::read_to_string(p.join("theme.generation")).ok());
    #[cfg(unix)]
    let dev_ino = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    Some(FileStamp {
        canonical,
        modified: meta.modified().ok(),
        len: meta.len(),
        light,
        generation,
        #[cfg(unix)]
        dev_ino,
    })
}

fn read_default_theme() -> (Stamp, Option<OmarchyPalette>) {
    for (dir, source) in crate::candidate_theme_dirs() {
        let Some(stamp) = dir_stamp(&dir) else {
            continue;
        };
        if let Ok(palette) = load_from_dir(&dir, source) {
            return (Some(stamp), Some(palette));
        }
    }
    (None, None)
}

fn active_stamp_for_default() -> Stamp {
    for (dir, _) in crate::candidate_theme_dirs() {
        if let Some(stamp) = dir_stamp(&dir) {
            return Some(stamp);
        }
    }
    None
}

fn send_latest(tx: &SyncSender<OmarchyPalette>, palette: OmarchyPalette) -> bool {
    match tx.try_send(palette) {
        Ok(()) | Err(TrySendError::Full(_)) => true,
        Err(TrySendError::Disconnected(_)) => false,
    }
}

/// Watches an Omarchy theme directory (or default search paths) and emits a new
/// `OmarchyPalette` whenever `colors.toml`, `light.mode`, `theme.generation`,
/// the theme directory/symlink, or a Unix `SIGUSR1` triggers a change.
pub struct ThemeWatcher {
    stop_pair: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<()>>,
    #[cfg(unix)]
    sig_id: Option<signal_hook_registry::SigId>,
    rx: Receiver<OmarchyPalette>,
}

impl ThemeWatcher {
    /// Starts watching default Omarchy theme locations (`$OMARCHY_THEME_DIR`,
    /// `~/.local/state/omarchy/current/theme`, `~/.config/omarchy/current/theme`)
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
        let stop_pair = Arc::new((Mutex::new(false), Condvar::new()));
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

        let (tx, rx) = mpsc::sync_channel(4);
        let stop_thread = Arc::clone(&stop_pair);
        let spawn_result = thread::Builder::new()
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
                        read_default_theme()
                    }
                };
                let (mut last_stamp, mut last_palette) = read_now();
                let mut consecutive_misses: u8 = 0;
                // Sub-slice wakeups slightly when listening for SIGUSR1 so hook reloads feel instant.
                let wait_step = if listen_sigusr1 {
                    interval.min(Duration::from_millis(50))
                } else {
                    interval
                };
                let mut elapsed_since_poll = Duration::ZERO;

                loop {
                    let (lock, cvar) = &*stop_thread;
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    let (guard, _) = cvar
                        .wait_timeout(guard, wait_step)
                        .unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    drop(guard);

                    let signaled = sig_flag.swap(false, Ordering::Relaxed);
                    elapsed_since_poll += wait_step;
                    if !signaled && elapsed_since_poll < interval {
                        continue;
                    }
                    elapsed_since_poll = Duration::ZERO;

                    let quick_stamp = match explicit_dir {
                        Some(ref dir) => dir_stamp(dir),
                        None => active_stamp_for_default(),
                    };
                    if signaled || quick_stamp != last_stamp {
                        let (fresh_stamp, next_palette) = read_now();
                        if let Some(palette) = next_palette {
                            consecutive_misses = 0;
                            last_stamp = fresh_stamp;
                            if last_palette.as_ref() != Some(&palette) {
                                last_palette = Some(palette.clone());
                                if !send_latest(&tx, palette) {
                                    break;
                                }
                            }
                        } else if explicit_dir.is_none() {
                            // `omarchy-theme-set` swaps `current/theme` via `rm -rf` + `mv`.
                            // Ignore brief transient misses so we don't flash FallbackDark.
                            consecutive_misses = consecutive_misses.saturating_add(1);
                            if consecutive_misses >= 8 {
                                last_stamp = None;
                                let fallback = OmarchyPalette::fallback_dark();
                                if last_palette.as_ref() != Some(&fallback) {
                                    last_palette = Some(fallback.clone());
                                    if !send_latest(&tx, fallback) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            });

        let handle = match spawn_result {
            Ok(h) => h,
            Err(e) => {
                #[cfg(unix)]
                if let Some(id) = sig_id {
                    signal_hook_registry::unregister(id);
                }
                return Err(format!("failed to spawn theme watcher thread: {e}"));
            }
        };

        Ok(Self {
            stop_pair,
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
        let (lock, cvar) = &*self.stop_pair;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
            cvar.notify_all();
        }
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
