//! Product-side background operations. These are RIONT features, not NT4
//! protocol: the `riont-nt4` engine crate stays free of them.

use crate::app::ToastKind;
use tokio::sync::mpsc::UnboundedSender;

/// Results from background operations, delivered to the UI as toasts.
pub type ToastTx = UnboundedSender<(ToastKind, String)>;

/// Fire-and-forget SSH restart of the robot user code. Runs entirely in a
/// background task; the outcome lands back in the UI as a toast. Never
/// touches NetworkTables — the command comes straight from config.json
/// (`system.ssh_user` + `system.restart_cmd`).
pub fn spawn_restart(toasts: ToastTx, host: String, user: String, cmd: String) {
    tokio::spawn(async move {
        let started = tokio::time::Instant::now();
        let output = tokio::process::Command::new("ssh")
            // tokio's output() leaves stdin INHERITED (unlike std), which
            // would hand the TUI's keystroke pipe to ssh and hang it.
            .stdin(std::process::Stdio::null())
            .arg("-o")
            .arg("ConnectTimeout=5")
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("StrictHostKeyChecking=no")
            .arg(format!("{}@{}", user, host))
            .arg(&cmd)
            .output()
            .await;
        let elapsed = started.elapsed().as_secs_f32();
        let result = match output {
            Ok(out) if out.status.success() => (
                ToastKind::Success,
                format!("robot code restarted in {:.2}s", elapsed),
            ),
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let detail = stderr
                    .lines()
                    .last()
                    .unwrap_or("ssh failed")
                    .trim()
                    .to_string();
                (ToastKind::Error, format!("restart failed: {}", detail))
            }
            Err(e) => (
                ToastKind::Error,
                format!("restart: ssh unavailable ({})", e),
            ),
        };
        toasts.send(result).ok();
    });
}

/// Coalesced background config writer: pin/unpin/toggle mutations enqueue a
/// snapshot without blocking the UI thread on disk I/O (Windows Defender / slow
/// disks). Intermediate snapshots are skipped when newer ones arrive, and
/// `flush()` drains the final snapshot synchronously on clean exit.
#[derive(Clone)]
pub struct ConfigSaver {
    tx: std::sync::mpsc::Sender<SaveMsg>,
    toasts: ToastTx,
}

enum SaveMsg {
    Save(Box<crate::config::Config>, ToastKind),
    Flush(std::sync::mpsc::SyncSender<()>),
}

fn merge_err_kind(prev: ToastKind, next: ToastKind) -> ToastKind {
    let rank = |k| match k {
        ToastKind::Success => 0,
        ToastKind::Info => 1,
        ToastKind::Warn => 2,
        ToastKind::Error => 3,
    };
    if rank(prev) >= rank(next) {
        prev
    } else {
        next
    }
}

fn process_batch(
    first: SaveMsg,
    rx: &std::sync::mpsc::Receiver<SaveMsg>,
    path: &std::path::Path,
    toasts: &ToastTx,
) {
    let mut latest: Option<(Box<crate::config::Config>, ToastKind)> = None;
    let mut flush_acks: Vec<std::sync::mpsc::SyncSender<()>> = Vec::new();
    let mut record = |msg: SaveMsg| match msg {
        SaveMsg::Save(cfg, kind) => {
            // Preserve the highest severity when snapshots coalesce so a later
            // Warn cannot downgrade an earlier unsaved Error.
            let merged_kind = match latest.take() {
                Some((_, prev_kind)) => merge_err_kind(prev_kind, kind),
                None => kind,
            };
            latest = Some((cfg, merged_kind));
        }
        SaveMsg::Flush(ack) => flush_acks.push(ack),
    };
    record(first);
    // Coalesce any queued snapshots to avoid redundant writes.
    while let Ok(next) = rx.try_recv() {
        record(next);
    }
    if let Some((cfg, err_kind)) = latest {
        if let Err(e) = cfg.save_to(path) {
            toasts.send((err_kind, format!("save config: {}", e))).ok();
        }
    }
    for ack in flush_acks {
        let _ = ack.send(());
    }
}

impl ConfigSaver {
    pub fn spawn(path: std::path::PathBuf, toasts: ToastTx) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<SaveMsg>();
        let worker_toasts = toasts.clone();
        std::thread::Builder::new()
            .name("riont-config-save".into())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    process_batch(msg, &rx, &path, &worker_toasts);
                }
            })
            .expect("spawn config saver");
        ConfigSaver { tx, toasts }
    }

    pub fn enqueue(&self, cfg: crate::config::Config, err_kind: ToastKind) {
        if self
            .tx
            .send(SaveMsg::Save(Box::new(cfg), err_kind))
            .is_err()
        {
            self.toasts
                .send((err_kind, "save config: writer stopped".into()))
                .ok();
        }
    }

    pub fn save_and_flush(&self, cfg: crate::config::Config, err_kind: ToastKind) {
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if self.tx.send(SaveMsg::Save(Box::new(cfg), err_kind)).is_ok()
            && self.tx.send(SaveMsg::Flush(ack_tx)).is_ok()
        {
            self.wait_ack(ack_rx, err_kind);
        } else {
            self.toasts
                .send((err_kind, "save config: writer stopped".into()))
                .ok();
        }
    }

    pub fn flush(&self) {
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if self.tx.send(SaveMsg::Flush(ack_tx)).is_ok() {
            self.wait_ack(ack_rx, ToastKind::Warn);
        } else {
            self.toasts
                .send((ToastKind::Warn, "save config: writer stopped".into()))
                .ok();
        }
    }

    fn wait_ack(&self, ack_rx: std::sync::mpsc::Receiver<()>, err_kind: ToastKind) {
        match ack_rx.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(()) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.toasts
                    .send((err_kind, "save config: timed out waiting for write".into()))
                    .ok();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                self.toasts
                    .send((err_kind, "save config: writer stopped".into()))
                    .ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "riont-ops-{}-{}-{}",
                label,
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cfg_with_target(target: &str) -> crate::config::Config {
        let mut cfg = crate::config::Config::with_defaults();
        cfg.last_target = Some(target.into());
        cfg
    }

    #[test]
    fn coalesced_multi_flush_acks_unblock_only_after_latest_write() {
        let dir = TempDir::new("coalesce");
        let path = dir.0.join("config.json");
        let (toast_tx, mut toast_rx) = tokio::sync::mpsc::unbounded_channel();
        let (tx, rx) = std::sync::mpsc::channel();
        let (ack1_tx, ack1_rx) = std::sync::mpsc::sync_channel(0);
        let (ack2_tx, ack2_rx) = std::sync::mpsc::sync_channel(0);

        tx.send(SaveMsg::Save(
            Box::new(cfg_with_target("10.0.0.1")),
            ToastKind::Warn,
        ))
        .unwrap();
        tx.send(SaveMsg::Flush(ack1_tx)).unwrap();
        tx.send(SaveMsg::Save(
            Box::new(cfg_with_target("10.0.0.2")),
            ToastKind::Error,
        ))
        .unwrap();
        tx.send(SaveMsg::Flush(ack2_tx)).unwrap();
        drop(tx);

        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            let first = rx.recv().expect("first msg");
            process_batch(first, &rx, &worker_path, &toast_tx);
        });

        let check_path = path.clone();
        let obs1 = std::thread::spawn(move || {
            ack1_rx.recv().expect("ack1");
            let txt = std::fs::read_to_string(&check_path).expect("file must exist at ack1");
            let parsed: crate::config::Config = serde_json::from_str(&txt).expect("valid json");
            assert_eq!(parsed.last_target.as_deref(), Some("10.0.0.2"));
        });
        let check_path2 = path.clone();
        let obs2 = std::thread::spawn(move || {
            ack2_rx.recv().expect("ack2");
            let txt = std::fs::read_to_string(&check_path2).expect("file must exist at ack2");
            let parsed: crate::config::Config = serde_json::from_str(&txt).expect("valid json");
            assert_eq!(parsed.last_target.as_deref(), Some("10.0.0.2"));
        });

        obs1.join().expect("observer 1");
        obs2.join().expect("observer 2");
        worker.join().expect("worker");
        assert!(toast_rx.try_recv().is_err());
    }

    #[test]
    fn coalesced_error_severity_is_preserved_on_failure() {
        // Pointing at an existing directory forces save_to to fail on all platforms.
        let dir = TempDir::new("severity");
        let (toast_tx, mut toast_rx) = tokio::sync::mpsc::unbounded_channel();
        let (tx, rx) = std::sync::mpsc::channel();
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);

        tx.send(SaveMsg::Save(
            Box::new(cfg_with_target("10.0.0.1")),
            ToastKind::Error,
        ))
        .unwrap();
        tx.send(SaveMsg::Save(
            Box::new(cfg_with_target("10.0.0.2")),
            ToastKind::Warn,
        ))
        .unwrap();
        tx.send(SaveMsg::Flush(ack_tx)).unwrap();

        let first = rx.recv().expect("first msg");
        process_batch(first, &rx, &dir.0, &toast_tx);
        ack_rx.recv().expect("ack after failed write");

        let (kind, msg) = toast_rx.try_recv().expect("error toast");
        assert_eq!(kind, ToastKind::Error);
        assert!(msg.starts_with("save config: "), "unexpected msg: {msg}");
    }

    #[test]
    fn config_saver_spawn_persists_latest_snapshot() {
        let dir = TempDir::new("spawn");
        let path = dir.0.join("config.json");
        let (toast_tx, mut toast_rx) = tokio::sync::mpsc::unbounded_channel();
        let saver = ConfigSaver::spawn(path.clone(), toast_tx);

        saver.enqueue(cfg_with_target("10.0.0.1"), ToastKind::Warn);
        saver.enqueue(cfg_with_target("10.0.0.2"), ToastKind::Warn);
        saver.save_and_flush(cfg_with_target("10.0.0.3"), ToastKind::Error);
        saver.flush();

        let txt = std::fs::read_to_string(&path).expect("read saved config");
        let parsed: crate::config::Config = serde_json::from_str(&txt).expect("parse config");
        assert_eq!(parsed.last_target.as_deref(), Some("10.0.0.3"));
        assert!(toast_rx.try_recv().is_err());

        let entries: Vec<String> = std::fs::read_dir(&dir.0)
            .expect("read temp dir")
            .map(|e| {
                e.expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(entries, vec!["config.json".to_string()]);
    }
}
