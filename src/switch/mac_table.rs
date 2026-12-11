use super::port::{PortId, Vlan};
use std::collections::HashMap;
use std::time::{Duration, Instant};

struct Entry {
    port: PortId,
    /// When this entry was last (re)learned — i.e. the last time a frame
    /// with this MAC as its *source* arrived, not the last time it was
    /// looked up as a destination. Matches real switch behavior: a host
    /// that's gone quiet ages out even if other hosts keep trying to
    /// reach it.
    last_seen: Instant,
}

/// How many entries the switch's MAC table holds by default before it stops
/// learning new MACs — in line with small hardware switches (8k–32k).
pub const DEFAULT_MAC_TABLE_CAPACITY: usize = 16_384;

/// Learned MAC -> port mappings, scoped per VLAN so learning in one VLAN can
/// never resolve a lookup in another — that scoping *is* the isolation
/// guarantee, not an add-on check elsewhere.
///
/// Bounded at `capacity` entries. Without a cap, a host spraying random
/// source MACs (the classic MAC-flooding attack) would grow the table —
/// and the daemon's memory — without limit for the whole aging window.
/// When full, new MACs simply aren't learned (frames to them flood, as
/// for any unknown destination), which is what hardware switches do;
/// existing entries still refresh and can still move between ports.
pub(crate) struct MacTable {
    entries: HashMap<(Vlan, [u8; 6]), Entry>,
    capacity: usize,
    refused: u64,
}

impl Default for MacTable {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_MAC_TABLE_CAPACITY)
    }
}

impl MacTable {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        MacTable {
            entries: HashMap::new(),
            capacity,
            refused: 0,
        }
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    /// Changes the cap. Shrinking below the current size evicts nothing —
    /// the table just learns no new MACs until aging brings it back under.
    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// How many new MACs have been turned away because the table was full.
    pub(crate) fn refused(&self) -> u64 {
        self.refused
    }

    /// Learns or refreshes `mac` behind `port`. Returns `false` (and
    /// counts it) if `mac` is new to `vlan` and the table is already at
    /// capacity; refreshing an existing entry always succeeds.
    ///
    /// `now` is supplied by the caller rather than read internally, so
    /// aging stays unit-testable without real time passing — advance a
    /// fake clock in a test the same way `Switch::forward` takes a frame
    /// instead of reading a socket itself.
    pub(crate) fn learn(&mut self, vlan: Vlan, mac: [u8; 6], port: PortId, now: Instant) -> bool {
        let entry = Entry {
            port,
            last_seen: now,
        };
        if let Some(existing) = self.entries.get_mut(&(vlan, mac)) {
            *existing = entry;
            return true;
        }
        if self.entries.len() >= self.capacity {
            self.refused += 1;
            return false;
        }
        self.entries.insert((vlan, mac), entry);
        true
    }

    pub(crate) fn lookup(&self, vlan: Vlan, mac: [u8; 6]) -> Option<PortId> {
        self.entries.get(&(vlan, mac)).map(|e| e.port)
    }

    /// Purges every entry learned against `port`, regardless of VLAN.
    pub(crate) fn remove_port(&mut self, port: PortId) {
        self.entries.retain(|_, e| e.port != port);
    }

    /// Evicts every entry not relearned within `max_age` of `now`. Returns
    /// how many were evicted.
    pub(crate) fn evict_older_than(&mut self, max_age: Duration, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, e| now.saturating_duration_since(e.last_seen) < max_age);
        before - self.entries.len()
    }
}
