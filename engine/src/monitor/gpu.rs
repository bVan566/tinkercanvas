//! Graphics adapters: what Task Manager shows, from the same documented
//! sources. Utilization and memory come from the "GPU Engine" and "GPU Adapter
//! Memory" performance counters, names and sizes from DXGI, and temperature
//! from the display driver where it reports one.

use super::{GpuInfo, GpuMemory};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::Performance::*;
use windows::core::w;

/// An adapter with less of its own memory than this shares system memory,
/// and that is the figure worth showing.
const INTEGRATED_BELOW: u64 = 512 << 20;
/// Adapters rarely come and go; an external GPU might.
const ENUMERATE_EVERY: Duration = Duration::from_secs(300);

struct Adapter {
    luid: u64,
    name: String,
    dedicated: u64,
    shared: u64,
    /// Kernel handle for temperature queries; 0 if it could not be opened.
    kmt: u32,
}

impl Drop for Adapter {
    fn drop(&mut self) {
        if self.kmt != 0 {
            let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.kmt }) };
        }
    }
}

pub struct GpuMonitor {
    query: PDH_HQUERY,
    engines: Option<PDH_HCOUNTER>,
    dedicated: Option<PDH_HCOUNTER>,
    shared: Option<PDH_HCOUNTER>,
    adapters: Vec<Adapter>,
    enumerated: Option<Instant>,
    /// Rate counters need two collections before they mean anything.
    primed: bool,
}

impl GpuMonitor {
    pub fn new() -> Self {
        let mut query = PDH_HQUERY::default();
        let opened = unsafe { PdhOpenQueryW(None, 0, &mut query) } == 0;
        let add = |path| {
            let mut counter = PDH_HCOUNTER::default();
            (opened && unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) } == 0).then_some(counter)
        };
        Self {
            engines: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
            dedicated: add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
            shared: add(w!("\\GPU Adapter Memory(*)\\Shared Usage")),
            query,
            adapters: Vec::new(),
            enumerated: None,
            primed: false,
        }
    }

    /// Starts a fresh measuring window, as after a pause.
    pub fn restart(&mut self) {
        self.primed = false;
    }

    pub fn sample(&mut self) -> Vec<GpuInfo> {
        if self.enumerated.is_none_or(|t| t.elapsed() >= ENUMERATE_EVERY) {
            self.adapters = adapters();
            self.enumerated = Some(Instant::now());
        }
        let collected = !self.query.is_invalid() && unsafe { PdhCollectQueryData(self.query) } == 0;
        let load = match self.engines {
            Some(c) if collected && self.primed => Some(busiest_engines(&values(c))),
            _ => None,
        };
        self.primed = collected;
        let sum = |c: Option<PDH_HCOUNTER>| {
            let mut by_adapter = HashMap::new();
            if let Some(c) = c.filter(|_| collected) {
                for (name, v) in values(c) {
                    if let Some(luid) = luid_of(&name) {
                        *by_adapter.entry(luid).or_insert(0.0) += v;
                    }
                }
            }
            by_adapter
        };
        let (dedicated, shared) = (sum(self.dedicated), sum(self.shared));
        self.adapters
            .iter()
            .map(|a| {
                let integrated = a.dedicated < INTEGRATED_BELOW;
                let (used, total) =
                    if integrated { (shared.get(&a.luid), a.shared) } else { (dedicated.get(&a.luid), a.dedicated) };
                GpuInfo {
                    luid: a.luid,
                    name: a.name.clone(),
                    // An adapter with no engine instances is idle, not unknown,
                    // once the counters themselves are working.
                    load: load.as_ref().map(|l| l.get(&a.luid).copied().unwrap_or(0.0)),
                    memory: used.filter(|_| total > 0).map(|u| GpuMemory {
                        used: (*u as u64).min(total),
                        total,
                        shared: integrated,
                    }),
                    temperature: temperature(a.kmt),
                }
            })
            .collect()
    }
}

impl Drop for GpuMonitor {
    fn drop(&mut self) {
        if !self.query.is_invalid() {
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

/// Every instance of a wildcard counter with its value.
fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    unsafe {
        let (mut bytes, mut count) = (0u32, 0u32);
        let status = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
        if status != PDH_MORE_DATA || bytes == 0 {
            return Vec::new();
        }
        // Items first, then the names they point to, in one buffer.
        let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(item)];
        let status =
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(buffer.as_mut_ptr()));
        if status != 0 {
            return Vec::new();
        }
        buffer[..count as usize]
            .iter()
            .filter(|i| i.FmtValue.CStatus == 0 || i.FmtValue.CStatus == 1) // valid, or valid but new
            .filter_map(|i| Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue)))
            .collect()
    }
}

/// Task Manager's figure: each engine's utilization summed over processes,
/// then the busiest engine of each adapter, as a fraction.
fn busiest_engines(instances: &[(String, f64)]) -> HashMap<u64, f32> {
    let mut engines: HashMap<(u64, &str), f64> = HashMap::new();
    for (name, v) in instances {
        // pid_1234_luid_0x00000000_0x0000d1a5_phys_0_eng_3_engtype_VideoDecode
        let (Some(luid), Some(at)) = (luid_of(name), name.find("_phys_")) else { continue };
        let engine = name[at..].split("_engtype_").next().unwrap_or("");
        *engines.entry((luid, engine)).or_insert(0.0) += v;
    }
    let mut busiest: HashMap<u64, f32> = HashMap::new();
    for ((luid, _), v) in engines {
        let v = (v / 100.0).clamp(0.0, 1.0) as f32;
        let b = busiest.entry(luid).or_insert(0.0);
        *b = b.max(v);
    }
    busiest
}

/// The adapter identifier inside a counter instance name.
fn luid_of(name: &str) -> Option<u64> {
    let rest = &name[name.find("luid_0x")? + 7..];
    let high = u32::from_str_radix(rest.get(..8)?, 16).ok()?;
    let low = u32::from_str_radix(rest.get(8..)?.strip_prefix("_0x")?.get(..8)?, 16).ok()?;
    Some((high as u64) << 32 | low as u64)
}

fn adapters() -> Vec<Adapter> {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
    let mut out: Vec<Adapter> = Vec::new();
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else { continue };
        let luid = (d.AdapterLuid.HighPart as u32 as u64) << 32 | d.AdapterLuid.LowPart as u64;
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || out.iter().any(|a| a.luid == luid) {
            continue;
        }
        let end = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: d.AdapterLuid, hAdapter: 0 };
        let kmt = if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_ok() { open.hAdapter } else { 0 };
        out.push(Adapter {
            luid,
            name: tidy_name(&String::from_utf16_lossy(&d.Description[..end])),
            dedicated: d.DedicatedVideoMemory as u64,
            shared: d.SharedSystemMemory as u64,
            kmt,
        });
    }
    // The adapter with the most memory of its own first: usually the one games use.
    out.sort_by_key(|a| std::cmp::Reverse(a.dedicated));
    out
}

/// The graphics adapters' names, the one with the most memory of its own first.
pub fn adapter_names() -> Vec<String> {
    adapters().into_iter().map(|a| a.name.clone()).collect()
}

/// "Intel(R) Iris(R) Xe Graphics" reads better as "Intel Iris Xe Graphics".
fn tidy_name(name: &str) -> String {
    name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Degrees Celsius, if the driver reports a temperature. Many integrated
/// GPUs and older drivers do not.
fn temperature(kmt: u32) -> Option<f32> {
    if kmt == 0 {
        return None;
    }
    let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: kmt,
        Type: KMTQAITYPE_ADAPTERPERFDATA,
        pPrivateDriverData: (&raw mut perf).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut q) }.ok().ok()?;
    // Tenths of a degree; zero means not reported.
    (perf.Temperature > 0 && perf.Temperature < 1500).then(|| perf.Temperature as f32 / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names_give_adapter_and_engine() {
        assert_eq!(luid_of("pid_1068_luid_0x00000001_0x00013a7f_phys_0_eng_0_engtype_3D"), Some(0x1_0001_3a7f));
        assert_eq!(luid_of("luid_0x00000000_0x00013e1b_phys_0"), Some(0x13e1b));
        assert_eq!(luid_of("_Total"), None);
        let i = [
            ("pid_1_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_3D".to_owned(), 30.0),
            ("pid_2_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_3D".to_owned(), 25.0),
            ("pid_2_luid_0x00000000_0x00000001_phys_0_eng_4_engtype_Copy".to_owned(), 70.0),
            ("pid_3_luid_0x00000000_0x00000002_phys_0_eng_0_engtype_3D".to_owned(), 250.0),
        ];
        let b = busiest_engines(&i);
        assert_eq!(b[&1], 0.7); // the copy engine, not 3D's 55%
        assert_eq!(b[&2], 1.0); // clamped
    }

    #[test]
    fn names_lose_trademark_marks() {
        assert_eq!(tidy_name("Intel(R) Iris(R) Xe Graphics"), "Intel Iris Xe Graphics");
        assert_eq!(tidy_name("NVIDIA GeForce RTX 4070"), "NVIDIA GeForce RTX 4070");
    }
}
