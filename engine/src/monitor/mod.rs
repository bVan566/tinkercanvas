//! Shared system monitoring. One service samples once per tick on behalf of
//! every widget; widgets only ever see [`Reading`]s.

mod gpu;
mod network;
mod sources;

/// Names of the graphics adapters, as the GPU widget shows them, the one with
/// the most memory of its own first.
pub fn gpu_names() -> Vec<String> {
    gpu::adapter_names()
}

/// Names of the network adapters the Network widget can show, the one Windows
/// uses for the internet first.
pub fn network_names() -> Vec<String> {
    network::NetworkMonitor::new().sample().adapters.into_iter().map(|a| a.name).collect()
}

use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Cpu,
    Memory,
    Storage,
    Gpu,
    Network,
}

/// One graphics adapter. Readings Windows does not give are `None`, never zero.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuInfo {
    /// Identifies the adapter while Windows runs.
    pub luid: u64,
    pub name: String,
    /// The busiest engine's share of time, 0..=1, as Task Manager shows it.
    pub load: Option<f32>,
    pub memory: Option<GpuMemory>,
    /// Degrees Celsius.
    pub temperature: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuMemory {
    pub used: u64,
    pub total: u64,
    /// System memory shared with an integrated GPU, rather than its own.
    pub shared: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetAdapter {
    pub luid: u64,
    /// The name in Network Connections, such as "Wi-Fi".
    pub name: String,
    pub description: String,
    pub connected: bool,
    /// Bytes per second since the last sample; `None` when there is no fair
    /// figure, as just after a reconnect.
    pub received: Option<f64>,
    pub sent: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetworkSample {
    /// The adapter in use first, then connected ones, then the rest.
    pub adapters: Vec<NetAdapter>,
    /// The adapter Windows sends internet traffic through, if any.
    pub active: Option<u64>,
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
    Gpu(Rc<[GpuInfo]>),
    Network(Rc<NetworkSample>),
}

impl Reading {
    pub fn topic(&self) -> Topic {
        match self {
            Reading::Cpu(_) => Topic::Cpu,
            Reading::Memory { .. } => Topic::Memory,
            Reading::Storage(_) => Topic::Storage,
            Reading::Gpu(_) => Topic::Gpu,
            Reading::Network(_) => Topic::Network,
        }
    }
}

/// Work finished off the UI thread.
enum Finished {
    Drives(Vec<DriveInfo>),
    Gpu(Vec<GpuInfo>),
}

enum GpuRequest {
    Sample,
    Restart,
}

pub struct MonitorService {
    cpu: sources::CpuClock,
    /// The GPU worker, started when a widget first wants GPU readings. The
    /// performance counters behind them take a moment to collect, which
    /// would otherwise hold up drawing.
    gpu: Option<Sender<GpuRequest>>,
    gpu_pending: bool,
    network: network::NetworkMonitor,
    storage_every: Duration,
    storage_due: Option<Instant>,
    storage_pending: bool,
    tx: Sender<Finished>,
    rx: Receiver<Finished>,
    /// Wakes the UI thread when work off it has finished.
    wake: fn(),
}

impl MonitorService {
    pub fn new(wake: fn()) -> Self {
        let (tx, rx) = channel();
        Self {
            cpu: sources::CpuClock::start(),
            gpu: None,
            gpu_pending: false,
            network: network::NetworkMonitor::new(),
            storage_every: Duration::from_secs(30),
            storage_due: None,
            storage_pending: false,
            tx,
            rx,
            wake,
        }
    }

    fn gpu_worker(&mut self) -> &Sender<GpuRequest> {
        self.gpu.get_or_insert_with(|| {
            let (requests, incoming) = channel();
            let (tx, wake) = (self.tx.clone(), self.wake);
            // Ends when the service, and with it the sender, is dropped.
            let _ = std::thread::Builder::new().name("gpu readings".into()).spawn(move || {
                let mut gpu = gpu::GpuMonitor::new();
                for request in incoming {
                    match request {
                        GpuRequest::Restart => gpu.restart(),
                        GpuRequest::Sample => {
                            let _ = tx.send(Finished::Gpu(gpu.sample()));
                            wake();
                        }
                    }
                }
            });
            requests
        })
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
        self.network.restart();
        if let Some(g) = &self.gpu {
            let _ = g.send(GpuRequest::Restart);
        }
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
        if wanted.contains(&Topic::Gpu) && !self.gpu_pending {
            self.gpu_pending = self.gpu_worker().send(GpuRequest::Sample).is_ok();
        }
        if wanted.contains(&Topic::Network) {
            out.push(Reading::Network(Rc::new(self.network.sample())));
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
                let _ = tx.send(Finished::Drives(sources::fixed_drives()));
                wake();
            });
        }
        out
    }

    /// Collects readings finished off the UI thread: the latest of each.
    pub fn take_finished(&mut self) -> Vec<Reading> {
        let (mut drives, mut gpu) = (None, None);
        for f in self.rx.try_iter() {
            match f {
                Finished::Drives(d) => drives = Some(d),
                Finished::Gpu(g) => gpu = Some(g),
            }
        }
        self.storage_pending &= drives.is_none();
        self.gpu_pending &= gpu.is_none();
        let drives = drives.map(|d| Reading::Storage(d.into()));
        drives.into_iter().chain(gpu.map(|g| Reading::Gpu(g.into()))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live readings and the cost of each sample on this computer:
    /// `cargo test -p tinkercanvas-engine live_sampling -- --ignored --nocapture`
    #[test]
    #[ignore = "reads this computer's hardware"]
    fn live_sampling() {
        let mut m = MonitorService::new(|| {});
        for i in 0..6 {
            let t = Instant::now();
            let mut r = m.sample(&[Topic::Gpu, Topic::Network]);
            let took = t.elapsed();
            std::thread::sleep(Duration::from_secs(1));
            r.extend(m.take_finished());
            for r in &r {
                match r {
                    Reading::Gpu(g) => g.iter().for_each(|g| println!("{i} gpu {g:?}")),
                    Reading::Network(n) => {
                        println!("{i} active {:?}", n.active);
                        n.adapters.iter().for_each(|a| println!("{i}   {a:?}"));
                    }
                    _ => {}
                }
            }
            println!("{i} UI thread spent {took:?}");
        }
    }
}
