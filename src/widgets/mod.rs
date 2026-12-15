//! TinkerCanvas's widgets: what each listens to and how a reading becomes the
//! values its Slint view displays. Adding a widget means adding a [`Spec`].

mod gauge;
mod storage;

use engine::widgets::Spec;

/// Slint code generated from `ui/`.
#[allow(clippy::all)]
pub mod ui {
    slint::include_modules!();
}

/// Every widget, in default stacking order.
pub const CATALOG: &[Spec] = &[
    Spec { id: "cpu", default_size: (264.0, 128.0), min_size: (136.0, 40.0), create: gauge::cpu },
    Spec { id: "memory", default_size: (264.0, 128.0), min_size: (136.0, 40.0), create: gauge::memory },
    Spec { id: "storage", default_size: (264.0, 168.0), min_size: (176.0, 40.0), create: storage::create },
];

/// Capacity in the units Windows uses: 1 GB = 2^30 bytes.
fn capacity(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    match gb {
        g if g >= 1024.0 => format!("{:.2} TB", g / 1024.0),
        g if g >= 10.0 => format!("{g:.0} GB"),
        g => format!("{g:.1} GB"),
    }
}

#[cfg(test)]
mod tests {
    use super::capacity;

    #[test]
    fn capacities_read_naturally() {
        assert_eq!(capacity(5 << 30), "5.0 GB");
        assert_eq!(capacity(238 << 30), "238 GB");
        assert_eq!(capacity(1536 << 30), "1.50 TB");
    }
}
