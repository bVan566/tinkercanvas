//! Network adapters and their traffic, from the interface table Windows keeps
//! (IP Helper). Rates come from the change in byte counters between samples,
//! guarded so that a reconnect, a counter reset or a long pause is never shown
//! as a burst of traffic.

use super::{NetAdapter, NetworkSample};
use std::collections::HashMap;
use std::time::Instant;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetBestInterfaceEx, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
};

const SOFTWARE_LOOPBACK: u32 = 24;
const TUNNEL: u32 = 131;
/// Flags of `InterfaceAndOperStatusFlags`.
const HARDWARE: u8 = 1;
const FILTER: u8 = 2;
/// Samples further apart than this restart the measurement instead of
/// averaging over a sleep or a long pause.
const LONGEST_GAP: f64 = 15.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Count {
    pub received: u64,
    pub sent: u64,
    pub connected: bool,
}

pub struct NetworkMonitor {
    last: HashMap<u64, (Count, Instant)>,
}

impl NetworkMonitor {
    pub fn new() -> Self {
        Self { last: HashMap::new() }
    }

    /// Forgets the previous counts, as after a pause.
    pub fn restart(&mut self) {
        self.last.clear();
    }

    pub fn sample(&mut self) -> NetworkSample {
        let now = Instant::now();
        let active_index = best_interface();
        let mut adapters = Vec::new();
        let mut active = None;
        let mut seen = HashMap::new();
        for row in interfaces() {
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let up = row.OperStatus == IfOperStatusUp;
            // Filter drivers repeat their adapter's traffic; loopback and
            // tunnels are not where traffic leaves the computer. Virtual
            // adapters (WAN miniports, VPNs) count only while Windows routes
            // internet traffic through them.
            let routed = Some(row.InterfaceIndex) == active_index;
            if flags & FILTER != 0
                || matches!(row.Type, SOFTWARE_LOOPBACK | TUNNEL)
                || (flags & HARDWARE == 0 && !routed)
            {
                continue;
            }
            let luid = unsafe { row.InterfaceLuid.Value };
            let count = Count { received: row.InOctets, sent: row.OutOctets, connected: up };
            let previous = self.last.get(&luid).map(|(c, at)| (*c, now.duration_since(*at).as_secs_f64()));
            let rates = previous
                .and_then(|(before, secs)| rate(before, count, secs, (row.ReceiveLinkSpeed, row.TransmitLinkSpeed)));
            seen.insert(luid, (count, now));
            if Some(row.InterfaceIndex) == active_index && up {
                active = Some(luid);
            }
            adapters.push(NetAdapter {
                luid,
                name: text(&row.Alias),
                description: text(&row.Description),
                connected: up,
                received: rates.map(|r| r.0),
                sent: rates.map(|r| r.1),
            });
        }
        // Adapters that went away are forgotten, so their return starts afresh.
        self.last = seen;
        adapters.sort_by(|a, b| {
            (Some(b.luid) == active, b.connected).cmp(&(Some(a.luid) == active, a.connected)).then(a.name.cmp(&b.name))
        });
        NetworkSample { adapters, active }
    }
}

/// Bytes per second received and sent between two counts `secs` apart, or
/// `None` where the difference would not be real traffic.
pub(crate) fn rate(before: Count, now: Count, secs: f64, link: (u64, u64)) -> Option<(f64, f64)> {
    if !(before.connected && now.connected) || !(0.1..=LONGEST_GAP).contains(&secs) {
        return None;
    }
    // Counters go backwards when a driver restarts.
    let received = now.received.checked_sub(before.received)? as f64 / secs;
    let sent = now.sent.checked_sub(before.sent)? as f64 / secs;
    // More than the link can carry is a counter jump, not traffic.
    // A speed of 0 or all ones means Windows does not know it.
    let within = |bytes: f64, bits: u64| bits == 0 || bits == u64::MAX || bytes * 8.0 <= bits as f64 * 1.5;
    (within(received, link.0) && within(sent, link.1)).then_some((received, sent))
}

struct Rows(*mut MIB_IF_TABLE2);

impl Drop for Rows {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0.cast()) };
    }
}

fn interfaces() -> Vec<windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2> {
    let mut table = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
        return Vec::new();
    }
    let rows = Rows(table);
    unsafe {
        let n = (*rows.0).NumEntries as usize;
        std::slice::from_raw_parts((*rows.0).Table.as_ptr(), n).to_vec()
    }
}

/// The interface Windows would send internet traffic through. Asking sends
/// nothing; it reads the routing table.
fn best_interface() -> Option<u32> {
    let mut index = 0u32;
    let v4 = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes([1, 1, 1, 1]) } },
        ..Default::default()
    };
    if unsafe { GetBestInterfaceEx((&raw const v4).cast::<SOCKADDR>(), &mut index) } == 0 {
        return Some(index);
    }
    let mut bytes = [0u8; 16];
    bytes[..4].copy_from_slice(&[0x26, 0x06, 0x47, 0x00]); // 2606:4700::1111
    bytes[14..].copy_from_slice(&[0x11, 0x11]);
    let v6 = SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        sin6_addr: IN6_ADDR { u: IN6_ADDR_0 { Byte: bytes } },
        ..Default::default()
    };
    (unsafe { GetBestInterfaceEx((&raw const v6).cast::<SOCKADDR>(), &mut index) } == 0).then_some(index)
}

fn text(chars: &[u16]) -> String {
    String::from_utf16_lossy(&chars[..chars.iter().position(|c| *c == 0).unwrap_or(chars.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(received: u64, sent: u64, connected: bool) -> Count {
        Count { received, sent, connected }
    }
    const LINK: (u64, u64) = (100_000_000, 100_000_000); // 100 Mb/s

    #[test]
    fn steady_traffic_is_measured() {
        assert_eq!(rate(c(1000, 500, true), c(3000, 1500, true), 2.0, LINK), Some((1000.0, 500.0)));
        assert_eq!(rate(c(0, 0, true), c(10, 10, true), 1.0, (0, u64::MAX)), Some((10.0, 10.0)));
    }

    #[test]
    fn reconnects_resets_and_pauses_are_not_traffic() {
        assert_eq!(rate(c(1000, 0, false), c(900_000, 0, true), 1.0, LINK), None); // just reconnected
        assert_eq!(rate(c(1000, 0, true), c(2000, 0, false), 1.0, LINK), None); // disconnected
        assert_eq!(rate(c(5000, 0, true), c(10, 0, true), 1.0, LINK), None); // counter reset
        assert_eq!(rate(c(0, 0, true), c(10, 0, true), 600.0, LINK), None); // after sleep
        assert_eq!(rate(c(0, 0, true), c(1_000_000_000, 0, true), 1.0, LINK), None); // beyond the link
    }
}
