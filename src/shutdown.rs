//! Globale Stopp-Steuerung und Auto-Shutdown-Timer.
//!
//! Alle Dienste erhalten ein [`CancellationToken`]. Der Timer, Ctrl+C oder der
//! Stopp-Button brechen es ab. Die Restzeit ist für die GUI jederzeit abfragbar,
//! und der Countdown lässt sich zur Laufzeit neu setzen oder abschalten.

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct ShutdownController {
    token: CancellationToken,
    deadline: watch::Sender<Option<Instant>>,
}

impl Default for ShutdownController {
    fn default() -> Self {
        Self::new()
    }
}

impl ShutdownController {
    pub fn new() -> Self {
        Self {
            token: CancellationToken::new(),
            deadline: watch::channel(None).0,
        }
    }

    /// Token, das jeder Dienst überwacht.
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    pub fn is_shutdown(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Alle Dienste sofort beenden.
    pub fn shutdown_now(&self) {
        self.token.cancel();
    }

    /// Countdown (neu) starten. `Duration::ZERO` deaktiviert den Timer.
    pub fn arm(&self, after: Duration) {
        let deadline = (!after.is_zero()).then(|| Instant::now() + after);
        self.deadline.send_replace(deadline);
    }

    pub fn disarm(&self) {
        self.deadline.send_replace(None);
    }

    /// Restzeit bis zum Auto-Shutdown oder `None`, wenn kein Timer läuft.
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline
            .borrow()
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    /// Startet die Timer-Task. Sie endet, sobald das Token abgebrochen ist.
    pub fn spawn_timer(&self) -> tokio::task::JoinHandle<()> {
        let token = self.token.clone();
        let mut rx = self.deadline.subscribe();
        tokio::spawn(async move {
            loop {
                let deadline = *rx.borrow_and_update();
                tokio::select! {
                    _ = token.cancelled() => return,
                    changed = rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    _ = sleep_until_opt(deadline) => {
                        tracing::warn!(target: "core", "{}", crate::tr!(
                            "Auto-Shutdown-Timer abgelaufen, alle Dienste werden beendet",
                            "Auto-shutdown timer expired, stopping all services"
                        ));
                        token.cancel();
                        return;
                    }
                }
            }
        })
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

/// Lesbare Restzeit, z. B. `14:05` oder `1:02:03`.
pub fn format_remaining(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn fires_after_deadline() {
        let ctl = ShutdownController::new();
        let timer = ctl.spawn_timer();
        ctl.arm(Duration::from_secs(15 * 60));

        tokio::time::sleep(Duration::from_secs(14 * 60)).await;
        assert!(!ctl.is_shutdown());
        assert_eq!(ctl.remaining(), Some(Duration::from_secs(60)));

        tokio::time::sleep(Duration::from_secs(61)).await;
        assert!(ctl.is_shutdown());
        timer.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn rearm_and_disarm() {
        let ctl = ShutdownController::new();
        let _timer = ctl.spawn_timer();
        ctl.arm(Duration::from_secs(10));
        tokio::time::sleep(Duration::from_secs(5)).await;

        // Verlängern: der alte Termin darf nicht mehr greifen.
        ctl.arm(Duration::from_secs(30));
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(!ctl.is_shutdown());

        ctl.disarm();
        assert_eq!(ctl.remaining(), None);
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert!(!ctl.is_shutdown());
    }

    #[tokio::test(start_paused = true)]
    async fn zero_duration_means_disabled() {
        let ctl = ShutdownController::new();
        let _timer = ctl.spawn_timer();
        ctl.arm(Duration::ZERO);
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert!(!ctl.is_shutdown());
    }

    #[tokio::test]
    async fn manual_shutdown_stops_timer_task() {
        let ctl = ShutdownController::new();
        let timer = ctl.spawn_timer();
        ctl.arm(Duration::from_secs(3600));
        ctl.shutdown_now();
        timer.await.unwrap();
        assert!(ctl.is_shutdown());
    }

    #[test]
    fn formatting() {
        assert_eq!(format_remaining(Duration::from_secs(845)), "14:05");
        assert_eq!(format_remaining(Duration::from_secs(3723)), "1:02:03");
    }
}
