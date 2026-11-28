//! Logging über `tracing`: gleichzeitig auf stdout, optional in eine Datei und in einen
//! Ringbuffer, aus dem die GUI-Live-Konsole liest.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use anyhow::{Context, Result};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, fmt};

use crate::servers::ServiceKind;

/// Standardkapazität des Ringbuffers (ältere Einträge werden verworfen).
pub const DEFAULT_CAPACITY: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// Fortlaufende Nummer; die GUI holt nur Einträge ab ihrer zuletzt gesehenen Nummer.
    pub seq: u64,
    pub time: SystemTime,
    pub level: Level,
    pub service: ServiceKind,
    pub message: String,
}

#[derive(Debug)]
struct Ring {
    entries: VecDeque<LogEntry>,
    capacity: usize,
    next_seq: u64,
}

/// Thread-sicherer, begrenzter Log-Speicher; billig klonbar.
#[derive(Debug, Clone)]
pub struct LogBuffer {
    inner: Arc<Mutex<Ring>>,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            inner: Arc::new(Mutex::new(Ring {
                entries: VecDeque::with_capacity(capacity.min(1024)),
                capacity,
                next_seq: 0,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Ring> {
        // Ein Panic in einem anderen Thread soll das Logging nicht lahmlegen.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&self, level: Level, service: ServiceKind, message: String) {
        let mut ring = self.lock();
        let seq = ring.next_seq;
        ring.next_seq += 1;
        if ring.entries.len() == ring.capacity {
            ring.entries.pop_front();
        }
        ring.entries.push_back(LogEntry {
            seq,
            time: SystemTime::now(),
            level,
            service,
            message,
        });
    }

    /// Alle noch vorhandenen Einträge mit `seq >= from`.
    pub fn since(&self, from: u64) -> Vec<LogEntry> {
        let ring = self.lock();
        let skip = ring.entries.partition_point(|e| e.seq < from);
        ring.entries.iter().skip(skip).cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        self.lock().entries.clear();
    }
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

/// `tracing`-Layer, der jedes Event in den [`LogBuffer`] schreibt.
struct BufferLayer {
    buffer: LogBuffer,
}

impl<S: Subscriber> Layer<S> for BufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: LayerContext<'_, S>) {
        let meta = event.metadata();
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        self.buffer.push(
            *meta.level(),
            ServiceKind::from_target(meta.target()),
            visitor.finish(),
        );
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: String,
}

impl MessageVisitor {
    fn finish(mut self) -> String {
        if !self.fields.is_empty() {
            if !self.message.is_empty() {
                self.message.push(' ');
            }
            self.message.push_str(self.fields.trim_start());
        }
        self.message
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={}", field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={:?}", field.name(), value);
        }
    }
}

/// Initialisiert das globale Logging und liefert den Ringbuffer für die GUI.
///
/// `verbosity`: 0 = info, 1 = debug, ab 2 = trace. `RUST_LOG` hat Vorrang.
pub fn init(log_file: Option<&Path>, verbosity: u8) -> Result<LogBuffer> {
    let default_level = match verbosity {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

    let file_layer = match log_file {
        Some(path) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).with_context(|| {
                    crate::trf!(
                        "Log-Verzeichnis {} nicht anlegbar",
                        "Cannot create log directory {}",
                        parent.display()
                    )
                })?;
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .with_context(|| {
                    crate::trf!(
                        "Logdatei {} nicht öffnbar",
                        "Cannot open log file {}",
                        path.display()
                    )
                })?;
            Some(fmt::layer().with_ansi(false).with_writer(Mutex::new(file)))
        }
        None => None,
    };

    let buffer = LogBuffer::default();
    tracing_subscriber::registry()
        .with(filter)
        .with(
            fmt::layer()
                .with_target(true)
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout())),
        )
        .with(file_layer)
        .with(BufferLayer {
            buffer: buffer.clone(),
        })
        .try_init()
        .context(crate::tr!(
            "Logging wurde bereits initialisiert",
            "Logging was already initialized"
        ))?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_drops_oldest_entries() {
        let buf = LogBuffer::new(3);
        for i in 0..5 {
            buf.push(Level::INFO, ServiceKind::Core, format!("msg {i}"));
        }
        let all = buf.since(0);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].message, "msg 2");
        assert_eq!(all[0].seq, 2);
        assert_eq!(buf.since(4).len(), 1);
        assert!(buf.since(5).is_empty());
    }

    #[test]
    fn layer_captures_message_fields_and_service() {
        let buf = LogBuffer::new(16);
        let subscriber = tracing_subscriber::registry().with(BufferLayer {
            buffer: buf.clone(),
        });
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(target: "tftp", client = "10.0.0.9", "Datei nicht gefunden");
        });
        let entries = buf.since(0);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, Level::WARN);
        assert_eq!(entries[0].service, ServiceKind::Tftp);
        assert_eq!(entries[0].message, "Datei nicht gefunden client=10.0.0.9");
    }

    #[test]
    fn clear_keeps_sequence_monotonic() {
        let buf = LogBuffer::new(8);
        buf.push(Level::INFO, ServiceKind::Core, "a".into());
        buf.clear();
        assert!(buf.is_empty());
        buf.push(Level::INFO, ServiceKind::Core, "b".into());
        assert_eq!(buf.since(0)[0].seq, 1);
    }
}
