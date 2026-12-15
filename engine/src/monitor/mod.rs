//! Shared system monitoring. One service samples once per tick on behalf of
//! every widget; widgets only ever see [`Reading`]s.

mod sources;

use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Cpu,
    Memory,
    Storage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DriveInfo {
    pub letter: char,
    pub label: String,
    pub used: u64,
    pub free: u64,
    pub total: u64,
}

/// A notification distributed to widgets.
#[derive(Clone, Debug)]
pub enum Reading {
    /// Utilization across all processors, 0..=1.
    Cpu(f32),
    Memory {
        used: u64,
        total: u64,
    },
    Storage(Rc<[DriveInfo]>),
}

impl Reading {
    pub fn topic(&self) -> Topic {
        match self {
            Reading::Cpu(_) => Topic::Cpu,
            Reading::Memory { .. } => Topic::Memory,
            Reading::Storage(_) => Topic::Storage,
        }
    }
}

pub struct MonitorService {
    cpu: sources::CpuClock,
    storage_every: Duration,
    storage_due: Option<Instant>,
    storage_pending: bool,
    tx: Sender<Vec<DriveInfo>>,
    rx: Receiver<Vec<DriveInfo>>,
    /// Wakes the UI thread when a storage scan has finished.
    wake: fn(),
}

impl MonitorService {
    pub fn new(wake: fn()) -> Self {
        let (tx, rx) = channel();
        Self {
            cpu: sources::CpuClock::start(),
            storage_every: Duration::from_secs(30),
            storage_due: None,
            storage_pending: false,
            tx,
            rx,
            wake,
        }
    }

    pub fn set_storage_interval(&mut self, every: Duration) {
        self.storage_every = every;
    }

    /// Forces a storage scan on the next sample (reload, drive arrival).
    pub fn invalidate_storage(&mut self) {
        self.storage_due = None;
    }

    /// Restarts the CPU measurement window, so the first figure after a pause
    /// covers recent activity rather than the whole pause.
    pub fn resume(&mut self) {
        self.cpu = sources::CpuClock::start();
    }

    /// Samples only what is currently wanted.
    pub fn sample(&mut self, wanted: &[Topic]) -> Vec<Reading> {
        let mut out = Vec::with_capacity(2);
        if wanted.contains(&Topic::Cpu)
            && let Some(load) = self.cpu.load()
        {
            out.push(Reading::Cpu(load));
        }
        if wanted.contains(&Topic::Memory)
            && let Some((used, total)) = sources::memory()
        {
            out.push(Reading::Memory { used, total });
        }
        if wanted.contains(&Topic::Storage)
            && !self.storage_pending
            && self.storage_due.is_none_or(|t| Instant::now() >= t)
        {
            // A sleeping disk can take seconds to answer, so ask off-thread.
            self.storage_pending = true;
            self.storage_due = Some(Instant::now() + self.storage_every);
            let (tx, wake) = (self.tx.clone(), self.wake);
            std::thread::spawn(move || {
                let _ = tx.send(sources::fixed_drives());
                wake();
            });
        }
        out
    }

    /// Collects a finished storage scan.
    pub fn take_storage(&mut self) -> Option<Reading> {
        let drives = self.rx.try_iter().last()?;
        self.storage_pending = false;
        Some(Reading::Storage(drives.into()))
    }
}
