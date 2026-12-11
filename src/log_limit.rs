//! Rate-limited logging for per-frame events on the forwarding path.
//!
//! `daemon::run`'s single `select!` task does all forwarding, and stderr
//! is locked and synchronous. Logging every dropped frame there means a
//! storm of bad or undeliverable frames makes forwarding *slower* exactly
//! when it most needs to keep up — the logging itself becomes part of the
//! overload. [`LogLimiter`] keeps the first occurrence of each kind of
//! event per port (so the detail of *what* went wrong is never lost) and
//! folds every repeat within the same window into one summary line.
//!
//! Pure bookkeeping, no I/O: callers print whatever lines it hands back,
//! which is what keeps it unit-testable.

use std::collections::HashMap;

use crate::switch::PortId;

/// Suppresses repeats of the same `(port, kind)` event between calls to
/// [`LogLimiter::flush`]. The daemon flushes on a fixed interval, which is
/// what makes "at most one line per kind per port per interval" hold.
#[derive(Default)]
pub struct LogLimiter {
    /// Keys seen since the last flush, mapped to how many *further*
    /// occurrences were suppressed after the first was logged.
    suppressed: HashMap<(PortId, &'static str), u64>,
}

impl LogLimiter {
    /// Records one `kind` event on `port`. Returns the line to log if this
    /// is the first such event since the last [`LogLimiter::flush`];
    /// otherwise counts it and returns `None`. `detail` is only built when
    /// it will actually be printed.
    pub fn note(
        &mut self,
        port: PortId,
        kind: &'static str,
        detail: impl FnOnce() -> String,
    ) -> Option<String> {
        if let Some(count) = self.suppressed.get_mut(&(port, kind)) {
            *count += 1;
            return None;
        }
        self.suppressed.insert((port, kind), 0);
        Some(format!("{port:?}: {}", detail()))
    }

    /// Ends the current window: returns one summary line per `(port,
    /// kind)` that had repeats suppressed since the last flush, sorted for
    /// stable output, and forgets everything so the next occurrence of
    /// each is logged in full again.
    pub fn flush(&mut self) -> Vec<String> {
        let mut lines: Vec<_> = self
            .suppressed
            .drain()
            .filter(|&(_, count)| count > 0)
            .collect();
        lines.sort_by_key(|&((port, kind), _)| (port.0, kind));
        lines
            .into_iter()
            .map(|((port, kind), count)| {
                format!(
                    "{port:?}: {count} more {kind} event{} suppressed",
                    if count == 1 { "" } else { "s" }
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_event_logs_and_repeats_are_counted() {
        let mut log = LogLimiter::default();
        assert_eq!(
            log.note(PortId(1), "queue full", || "queue full".into()),
            Some("PortId(1): queue full".to_owned())
        );
        assert_eq!(
            log.note(PortId(1), "queue full", || "queue full".into()),
            None
        );
        assert_eq!(
            log.note(PortId(1), "queue full", || "queue full".into()),
            None
        );
        assert_eq!(
            log.flush(),
            vec!["PortId(1): 2 more queue full events suppressed".to_owned()]
        );
    }

    #[test]
    fn ports_and_kinds_are_tracked_separately() {
        let mut log = LogLimiter::default();
        assert!(log.note(PortId(1), "a", String::new).is_some());
        assert!(log.note(PortId(2), "a", String::new).is_some());
        assert!(log.note(PortId(1), "b", String::new).is_some());
        assert!(log.note(PortId(1), "a", String::new).is_none());
        assert_eq!(
            log.flush(),
            vec!["PortId(1): 1 more a event suppressed".to_owned()]
        );
    }

    #[test]
    fn flush_starts_a_new_window() {
        let mut log = LogLimiter::default();
        assert!(log.note(PortId(1), "a", String::new).is_some());
        assert!(log.flush().is_empty(), "no repeats, so no summary line");
        assert!(
            log.note(PortId(1), "a", String::new).is_some(),
            "first event after a flush logs in full again"
        );
    }

    #[test]
    fn detail_is_only_built_when_logged() {
        let mut log = LogLimiter::default();
        let _ = log.note(PortId(1), "a", String::new);
        let _ = log.note(PortId(1), "a", || unreachable!("suppressed"));
    }
}
