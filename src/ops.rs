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
}

enum SaveMsg {
    Save(Box<crate::config::Config>),
    Flush(std::sync::mpsc::SyncSender<()>),
}

impl ConfigSaver {
    pub fn spawn(path: std::path::PathBuf, toasts: ToastTx) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<SaveMsg>();
        std::thread::Builder::new()
            .name("riont-config-save".into())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    let mut latest: Option<Box<crate::config::Config>> = None;
                    let mut flush_ack: Option<std::sync::mpsc::SyncSender<()>> = None;
                    match msg {
                        SaveMsg::Save(cfg) => latest = Some(cfg),
                        SaveMsg::Flush(ack) => flush_ack = Some(ack),
                    }
                    // Coalesce any queued snapshots to avoid redundant writes.
                    while let Ok(next) = rx.try_recv() {
                        match next {
                            SaveMsg::Save(cfg) => latest = Some(cfg),
                            SaveMsg::Flush(ack) => {
                                if let Some(prev) = flush_ack.replace(ack) {
                                    let _ = prev.send(());
                                }
                            }
                        }
                    }
                    if let Some(cfg) = latest {
                        if let Err(e) = cfg.save_to(&path) {
                            toasts
                                .send((ToastKind::Warn, format!("save config: {}", e)))
                                .ok();
                        }
                    }
                    if let Some(ack) = flush_ack {
                        let _ = ack.send(());
                    }
                }
            })
            .expect("spawn config saver");
        ConfigSaver { tx }
    }

    pub fn enqueue(&self, cfg: crate::config::Config) {
        let _ = self.tx.send(SaveMsg::Save(Box::new(cfg)));
    }

    pub fn save_and_flush(&self, cfg: crate::config::Config) {
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if self.tx.send(SaveMsg::Save(Box::new(cfg))).is_ok()
            && self.tx.send(SaveMsg::Flush(ack_tx)).is_ok()
        {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }

    pub fn flush(&self) {
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if self.tx.send(SaveMsg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}
