// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeMap;
use std::time::Duration;

use crate::catchlog::CatchRecord;

#[derive(Default, Clone)]
struct ShakeTotal {
    total: Duration,
    count: u32,
}

#[derive(Default, Clone)]
pub struct SessionStats {
    caught: u32,
    lost: u32,
    mutations: BTreeMap<String, u32>,
    /// How often each fish was caught, by its name in lower case.
    fish: BTreeMap<String, u32>,
    shakes: BTreeMap<String, ShakeTotal>,
}

impl SessionStats {
    pub fn record(&mut self, record: &CatchRecord) {
        if record.success {
            self.caught += 1;
            if let Some(name) = record.fish.name.as_deref() {
                *self.fish.entry(name.trim().to_lowercase()).or_default() += 1;
            }
            for name in record.fish.traits() {
                *self.mutations.entry(name.to_string()).or_default() += 1;
            }
        } else {
            self.lost += 1;
        }
        if let Some(shake) = &record.shake {
            let entry = self.shakes.entry(shake.mode.clone()).or_default();
            entry.total += shake.duration;
            entry.count += 1;
        }
    }

    pub fn caught(&self) -> u32 {
        self.caught
    }

    pub fn lost(&self) -> u32 {
        self.lost
    }

    /// How many caught fish have `target` in their name, so "Radiant Crystal" also counts a "Big Radiant Crystal".
    pub fn caught_of(&self, target: &str) -> u32 {
        let target = target.trim().to_lowercase();
        if target.is_empty() {
            return 0;
        }
        self.fish.iter().filter(|(name, _)| name.contains(&target)).map(|(_, count)| count).sum()
    }

    pub fn success_rate(&self) -> Option<f64> {
        let attempts = self.caught + self.lost;
        (attempts > 0).then(|| f64::from(self.caught) / f64::from(attempts))
    }

    pub fn fish_per_hour(&self, runtime: Duration) -> Option<f64> {
        (self.caught > 0 && !runtime.is_zero()).then(|| f64::from(self.caught) * 3600.0 / runtime.as_secs_f64())
    }

    #[cfg(test)]
    pub fn mutations(&self) -> &BTreeMap<String, u32> {
        &self.mutations
    }

    #[cfg(test)]
    pub fn shake_average(&self, mode: &str) -> Option<Duration> {
        self.shakes.get(mode).map(|s| s.total / s.count)
    }
}

pub fn format_runtime(runtime: Duration) -> String {
    let total = runtime.as_secs();
    format!("{}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catchlog::{FishInfo, Shake};

    fn catch(success: bool, mutation: Option<&str>, shake: Option<(&str, u64)>) -> CatchRecord {
        CatchRecord {
            timestamp: String::new(),
            fish: FishInfo { mutation: mutation.map(str::to_string), ..Default::default() },
            duration: Duration::from_secs(2),
            success,
            config: "Dynamic".to_string(),
            rod: None,
            shake: shake.map(|(mode, ms)| Shake { mode: mode.to_string(), duration: Duration::from_millis(ms) }),
        }
    }

    #[test]
    fn rates_are_none_without_catches() {
        let stats = SessionStats::default();
        assert_eq!(stats.success_rate(), None);
        assert_eq!(stats.fish_per_hour(Duration::from_secs(3600)), None);
    }

    #[test]
    fn success_rate_and_fish_per_hour() {
        let mut stats = SessionStats::default();
        for _ in 0..3 {
            stats.record(&catch(true, None, None));
        }
        stats.record(&catch(false, None, None));
        assert_eq!(stats.caught(), 3);
        assert_eq!(stats.lost(), 1);
        assert_eq!(stats.success_rate(), Some(0.75));
        assert_eq!(stats.fish_per_hour(Duration::from_secs(7200)), Some(1.5));
        assert_eq!(stats.fish_per_hour(Duration::ZERO), None);
    }

    #[test]
    fn mutations_count_only_caught_fish() {
        let mut stats = SessionStats::default();
        stats.record(&catch(true, Some("Gold"), None));
        stats.record(&catch(true, Some("Gold"), None));
        stats.record(&catch(true, Some("Shiny"), None));
        stats.record(&catch(false, Some("Gold"), None));
        assert_eq!(stats.mutations().get("Gold"), Some(&2));
        assert_eq!(stats.mutations().get("Shiny"), Some(&1));
    }

    #[test]
    fn each_trait_of_a_catch_is_counted_and_none_is_nothing() {
        let mut stats = SessionStats::default();
        stats.record(&catch(true, Some("Shiny Sparkling"), None));
        stats.record(&catch(true, Some(""), None));
        assert_eq!(stats.mutations().len(), 2);
        assert_eq!(stats.mutations().get("Sparkling"), Some(&1));
    }

    #[test]
    fn shake_average_is_kept_per_mode() {
        let mut stats = SessionStats::default();
        stats.record(&catch(true, None, Some(("Enter", 400))));
        stats.record(&catch(true, None, Some(("Enter", 600))));
        stats.record(&catch(true, None, Some(("Click", 900))));
        assert_eq!(stats.shake_average("Enter"), Some(Duration::from_millis(500)));
        assert_eq!(stats.shake_average("Click"), Some(Duration::from_millis(900)));
        assert_eq!(stats.shake_average("Missing"), None);
    }

    #[test]
    fn runtime_is_hours_minutes_seconds() {
        assert_eq!(format_runtime(Duration::from_secs(3725)), "1:02:05");
        assert_eq!(format_runtime(Duration::ZERO), "0:00:00");
    }
}
