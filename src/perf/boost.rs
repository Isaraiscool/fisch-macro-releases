// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Performance boost: Roblox gets high priority and the first CCD's CPUs (its own L3 cache), Lurebound the last
//! CCD's. What Roblox had before is remembered and put back when the boost is turned off or Lurebound closes.
//! Only Roblox and Lurebound itself are ever touched.

/// HIGH_PRIORITY_CLASS.
pub const HIGH_PRIORITY: u32 = 0x80;
/// ERROR_ACCESS_DENIED.
pub const ACCESS_DENIED: u32 = 5;

/// Which CPUs go to whom, worked out from the CPU's L3 cache groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Roblox's CPUs: the first CCD.
    pub roblox: u64,
    /// Lurebound's CPUs: the last CCD. None on a CPU with one L3 cache, where Lurebound is left alone.
    pub own: Option<u64>,
    /// One physical core of the first CCD (both its SMT threads), for the split threads option.
    pub main_core: u64,
}

impl Layout {
    /// From the CPU masks of each L3 cache and of each physical core. None when there is nothing to go on.
    pub fn from_masks(l3: &[u64], cores: &[u64]) -> Option<Self> {
        let mut groups: Vec<u64> = l3.iter().copied().filter(|&mask| mask != 0).collect();
        groups.sort_by_key(|mask| mask.trailing_zeros());
        groups.dedup();
        let first = *groups.first()?;
        let own = (groups.len() > 1).then(|| *groups.last().unwrap_or(&first));
        let main_core = cores
            .iter()
            .copied()
            .filter(|&core| core != 0 && core & first == core)
            .min_by_key(|core| core.trailing_zeros())
            .unwrap_or(first.isolate_lowest_one());
        Some(Self { roblox: first, own, main_core })
    }
}

/// "CPUs 0-15" for a mask of CPUs 0 to 15.
pub fn cpus(mask: u64) -> String {
    let mut parts = Vec::new();
    let mut cpu = 0u32;
    while cpu < 64 {
        if mask >> cpu & 1 == 1 {
            let start = cpu;
            while cpu + 1 < 64 && mask >> (cpu + 1) & 1 == 1 {
                cpu += 1;
            }
            parts.push(if start == cpu { start.to_string() } else { format!("{start}-{cpu}") });
        }
        cpu += 1;
    }
    let plural = if mask.count_ones() == 1 { "CPU" } else { "CPUs" };
    format!("{plural} {}", parts.join(","))
}

/// A Windows error code in words.
pub fn error_text(code: u32) -> String {
    if code == ACCESS_DENIED { "access denied".into() } else { format!("error {code}") }
}

/// What the boost may do to a process. Errors are Windows error codes.
pub trait ProcessControl {
    fn priority(&mut self, pid: u32) -> Result<u32, u32>;
    fn set_priority(&mut self, pid: u32, class: u32) -> Result<(), u32>;
    fn affinity(&mut self, pid: u32) -> Result<u64, u32>;
    fn set_affinity(&mut self, pid: u32, mask: u64) -> Result<(), u32>;
    fn own_affinity(&mut self) -> Result<u64, u32>;
    fn set_own_affinity(&mut self, mask: u64) -> Result<(), u32>;
}

/// What Roblox had before the boost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Original {
    pid: u32,
    priority: u32,
    affinity: u64,
}

#[derive(Default)]
pub struct Booster {
    roblox: Option<Original>,
    own: Option<u64>,
    /// The Roblox that refused, so it is not asked again every tick.
    refused: Option<u32>,
    status: Option<String>,
}

impl Booster {
    /// Brings the boost in line with `want`, for the Roblox running now (`pid`). Called once a tick.
    pub fn update(&mut self, sys: &mut dyn ProcessControl, want: bool, pid: Option<u32>, layout: Option<Layout>) {
        if !want {
            if self.roblox.is_some() || self.own.is_some() {
                self.restore(sys);
            }
            self.refused = None;
            self.status = None;
            return;
        }
        let Some(layout) = layout else {
            self.status = Some("Can't read the CPU layout".into());
            return;
        };
        if let Some(original) = self.roblox
            && Some(original.pid) != pid
        {
            // That Roblox closed: there is nothing to put back.
            log::info!("Performance boost: Roblox (pid {}) is gone", original.pid);
            self.roblox = None;
        }
        if self.own.is_none()
            && let Some(own) = layout.own
        {
            match sys.own_affinity().and_then(|before| sys.set_own_affinity(own).map(|()| before)) {
                Ok(before) => {
                    log::info!("Performance boost: Lurebound on {}", cpus(own));
                    self.own = Some(before);
                }
                Err(code) => log::warn!("Performance boost: can't move Lurebound to {} ({})", cpus(own), error_text(code)),
            }
        }
        let Some(pid) = pid else {
            self.status = Some("On \u{b7} waiting for Roblox".into());
            return;
        };
        if self.roblox.is_none() && self.refused != Some(pid) {
            match boost(sys, pid, layout.roblox) {
                Ok(original) => {
                    log::info!("Performance boost: Roblox (pid {pid}) set to high priority on {}", cpus(layout.roblox));
                    self.roblox = Some(original);
                }
                Err(why) => {
                    log::warn!("Performance boost: can't change Roblox (pid {pid}): {why}");
                    self.refused = Some(pid);
                    self.status = Some(format!("Roblox refused: {why}"));
                }
            }
        }
        if self.roblox.is_some() {
            let own = layout.own.map_or(String::new(), |own| format!(", Lurebound {}", cpus(own)));
            self.status = Some(format!("Roblox high priority on {}{own}", cpus(layout.roblox)));
        }
    }

    /// Puts back what Roblox and Lurebound had. Called when the boost is turned off and when Lurebound closes.
    pub fn restore(&mut self, sys: &mut dyn ProcessControl) {
        if let Some(original) = self.roblox.take() {
            let priority = sys.set_priority(original.pid, original.priority);
            let affinity = sys.set_affinity(original.pid, original.affinity);
            match priority.and(affinity) {
                Ok(()) => log::info!("Performance boost off: Roblox (pid {}) back to its own priority and {}", original.pid, cpus(original.affinity)),
                Err(code) => log::warn!("Performance boost off: can't put Roblox (pid {}) back ({})", original.pid, error_text(code)),
            }
        }
        if let Some(before) = self.own.take()
            && let Err(code) = sys.set_own_affinity(before)
        {
            log::warn!("Performance boost off: can't put Lurebound back on {} ({})", cpus(before), error_text(code));
        }
    }

    /// The pid of the boosted Roblox, if it is boosted.
    pub fn boosted(&self) -> Option<u32> {
        self.roblox.map(|original| original.pid)
    }

    /// One line on what the boost is doing, while it is on.
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }
}

/// Raises Roblox to high priority on `mask`, and returns what it had. Undoes a half-done change on failure.
fn boost(sys: &mut dyn ProcessControl, pid: u32, mask: u64) -> Result<Original, String> {
    let priority = sys.priority(pid).map_err(|code| format!("can't read its priority ({})", error_text(code)))?;
    let affinity = sys.affinity(pid).map_err(|code| format!("can't read its CPUs ({})", error_text(code)))?;
    sys.set_priority(pid, HIGH_PRIORITY).map_err(|code| format!("can't raise its priority ({})", error_text(code)))?;
    // Only CPUs it may use already; a mask it does not share is replaced by the whole first CCD.
    let wanted = if affinity & mask != 0 { affinity & mask } else { mask };
    if let Err(code) = sys.set_affinity(pid, wanted) {
        let _ = sys.set_priority(pid, priority);
        return Err(format!("can't set its CPUs ({})", error_text(code)));
    }
    Ok(Original { pid, priority, affinity })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Processes held in maps; `refuse` lists pids whose changes are denied.
    #[derive(Default)]
    pub(crate) struct FakeProcesses {
        pub priority: HashMap<u32, u32>,
        pub affinity: HashMap<u32, u64>,
        pub own: u64,
        pub refuse: Vec<u32>,
    }

    impl FakeProcesses {
        pub(crate) fn with(pids: &[u32]) -> Self {
            let mut fake = Self { own: u64::from(u32::MAX), ..Self::default() };
            for &pid in pids {
                fake.priority.insert(pid, 0x20);
                fake.affinity.insert(pid, u64::from(u32::MAX));
            }
            fake
        }
    }

    impl ProcessControl for FakeProcesses {
        fn priority(&mut self, pid: u32) -> Result<u32, u32> {
            self.priority.get(&pid).copied().ok_or(87)
        }
        fn set_priority(&mut self, pid: u32, class: u32) -> Result<(), u32> {
            if self.refuse.contains(&pid) {
                return Err(ACCESS_DENIED);
            }
            *self.priority.get_mut(&pid).ok_or(87u32)? = class;
            Ok(())
        }
        fn affinity(&mut self, pid: u32) -> Result<u64, u32> {
            self.affinity.get(&pid).copied().ok_or(87)
        }
        fn set_affinity(&mut self, pid: u32, mask: u64) -> Result<(), u32> {
            if self.refuse.contains(&pid) {
                return Err(ACCESS_DENIED);
            }
            *self.affinity.get_mut(&pid).ok_or(87u32)? = mask;
            Ok(())
        }
        fn own_affinity(&mut self) -> Result<u64, u32> {
            Ok(self.own)
        }
        fn set_own_affinity(&mut self, mask: u64) -> Result<(), u32> {
            self.own = mask;
            Ok(())
        }
    }

    pub(crate) fn ryzen() -> Layout {
        let cores: Vec<u64> = (0..16).map(|core| 0b11u64 << (core * 2)).collect();
        Layout::from_masks(&[0xFFFF_0000, 0xFFFF], &cores).expect("a layout")
    }

    #[test]
    fn the_layout_gives_roblox_the_first_ccd_and_lurebound_the_last() {
        let layout = ryzen();
        assert_eq!(layout, Layout { roblox: 0xFFFF, own: Some(0xFFFF_0000), main_core: 0b11 });
        assert_eq!(cpus(layout.roblox), "CPUs 0-15");
        assert_eq!(cpus(0b1011), "CPUs 0-1,3");
        assert_eq!(cpus(1 << 4), "CPU 4");
        let single = Layout::from_masks(&[0xFF, 0xFF], &[]).expect("a layout");
        assert_eq!(single, Layout { roblox: 0xFF, own: None, main_core: 1 });
        assert_eq!(Layout::from_masks(&[], &[]), None);
    }

    #[test]
    fn on_boosts_roblox_and_moves_lurebound_and_off_puts_both_back() {
        let mut sys = FakeProcesses::with(&[100]);
        let mut booster = Booster::default();
        booster.update(&mut sys, true, Some(100), Some(ryzen()));
        assert_eq!(sys.priority[&100], HIGH_PRIORITY);
        assert_eq!(sys.affinity[&100], 0xFFFF);
        assert_eq!(sys.own, 0xFFFF_0000);
        assert_eq!(booster.boosted(), Some(100));
        assert!(booster.status().is_some_and(|line| line.contains("CPUs 0-15")));
        booster.update(&mut sys, false, Some(100), Some(ryzen()));
        assert_eq!(sys.priority[&100], 0x20);
        assert_eq!(sys.affinity[&100], u64::from(u32::MAX));
        assert_eq!(sys.own, u64::from(u32::MAX));
        assert_eq!(booster.boosted(), None);
        assert_eq!(booster.status(), None);
    }

    #[test]
    fn a_new_roblox_is_boosted_again_and_only_it_is_restored() {
        let mut sys = FakeProcesses::with(&[100, 200]);
        let mut booster = Booster::default();
        booster.update(&mut sys, true, Some(100), Some(ryzen()));
        // Roblox 100 closes, 200 starts.
        sys.priority.remove(&100);
        sys.affinity.remove(&100);
        booster.update(&mut sys, true, None, Some(ryzen()));
        assert_eq!(booster.boosted(), None);
        booster.update(&mut sys, true, Some(200), Some(ryzen()));
        assert_eq!(booster.boosted(), Some(200));
        assert_eq!(sys.priority[&200], HIGH_PRIORITY);
        booster.restore(&mut sys);
        assert_eq!(sys.priority[&200], 0x20);
        assert_eq!(sys.affinity[&200], u64::from(u32::MAX));
    }

    #[test]
    fn a_refusal_is_logged_once_and_leaves_roblox_as_it_was() {
        let mut sys = FakeProcesses::with(&[100]);
        sys.refuse.push(100);
        let mut booster = Booster::default();
        for _ in 0..3 {
            booster.update(&mut sys, true, Some(100), Some(ryzen()));
        }
        assert_eq!(booster.boosted(), None);
        assert_eq!(sys.priority[&100], 0x20);
        assert!(booster.status().is_some_and(|line| line.contains("access denied")), "{:?}", booster.status());
    }

    #[test]
    fn a_failed_affinity_puts_the_priority_back() {
        struct NoAffinity(FakeProcesses);
        impl ProcessControl for NoAffinity {
            fn priority(&mut self, pid: u32) -> Result<u32, u32> {
                self.0.priority(pid)
            }
            fn set_priority(&mut self, pid: u32, class: u32) -> Result<(), u32> {
                self.0.set_priority(pid, class)
            }
            fn affinity(&mut self, pid: u32) -> Result<u64, u32> {
                self.0.affinity(pid)
            }
            fn set_affinity(&mut self, _: u32, _: u64) -> Result<(), u32> {
                Err(ACCESS_DENIED)
            }
            fn own_affinity(&mut self) -> Result<u64, u32> {
                self.0.own_affinity()
            }
            fn set_own_affinity(&mut self, mask: u64) -> Result<(), u32> {
                self.0.set_own_affinity(mask)
            }
        }
        let mut sys = NoAffinity(FakeProcesses::with(&[100]));
        let mut booster = Booster::default();
        booster.update(&mut sys, true, Some(100), Some(ryzen()));
        assert_eq!(sys.0.priority[&100], 0x20);
        assert_eq!(booster.boosted(), None);
    }
}
