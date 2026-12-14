//! Past readings, for graphs and statistics.
//!
//! [`History`] keeps the readings of the last few minutes (the time range of the graphs) and,
//! for each [`Metric`], the minimum, maximum and average since it was created or reset.

use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};

use crate::readings::Readings;

/// Default time range of the graphs, as in the C++ version (`graphRange`).
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(600);

/// Upper bound on stored samples, whatever the window and refresh interval.
const MAX_SAMPLES: usize = 100_000;

/// A value of [`Readings`] that can be plotted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Metric {
    GpuClock,
    MemClock,
    GpuVoltage,
    TempEdge,
    TempJunction,
    TempMem,
    FanRpm,
    FanPercent,
    GpuBusy,
    MemBusy,
    VramUsed,
    VramPercent,
    GttUsed,
    Power,
}

/// Unit of a [`Metric`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    Megahertz,
    Millivolt,
    Celsius,
    Rpm,
    Percent,
    Mebibyte,
    Watt,
}

impl Unit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Megahertz => "MHz",
            Self::Millivolt => "mV",
            Self::Celsius => "°C",
            Self::Rpm => "RPM",
            Self::Percent => "%",
            Self::Mebibyte => "MiB",
            Self::Watt => "W",
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

impl Metric {
    pub const ALL: [Metric; 14] = [
        Self::GpuClock,
        Self::MemClock,
        Self::GpuVoltage,
        Self::TempEdge,
        Self::TempJunction,
        Self::TempMem,
        Self::FanRpm,
        Self::FanPercent,
        Self::GpuBusy,
        Self::MemBusy,
        Self::VramUsed,
        Self::VramPercent,
        Self::GttUsed,
        Self::Power,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::GpuClock => "GPU clock",
            Self::MemClock => "Memory clock",
            Self::GpuVoltage => "GPU voltage",
            Self::TempEdge => "Temperature (edge)",
            Self::TempJunction => "Temperature (junction)",
            Self::TempMem => "Temperature (memory)",
            Self::FanRpm => "Fan speed",
            Self::FanPercent => "Fan speed",
            Self::GpuBusy => "GPU load",
            Self::MemBusy => "Memory controller load",
            Self::VramUsed => "VRAM used",
            Self::VramPercent => "VRAM used",
            Self::GttUsed => "GTT used",
            Self::Power => "Power",
        }
    }

    pub fn unit(self) -> Unit {
        match self {
            Self::GpuClock | Self::MemClock => Unit::Megahertz,
            Self::GpuVoltage => Unit::Millivolt,
            Self::TempEdge | Self::TempJunction | Self::TempMem => Unit::Celsius,
            Self::FanRpm => Unit::Rpm,
            Self::FanPercent | Self::GpuBusy | Self::MemBusy | Self::VramPercent => Unit::Percent,
            Self::VramUsed | Self::GttUsed => Unit::Mebibyte,
            Self::Power => Unit::Watt,
        }
    }

    /// The metric's value in `readings`, if available.
    pub fn value(self, r: &Readings) -> Option<f64> {
        match self {
            Self::GpuClock => r.gpu_clock_mhz.map(f64::from),
            Self::MemClock => r.mem_clock_mhz.map(f64::from),
            Self::GpuVoltage => r.gpu_voltage_mv.map(f64::from),
            Self::TempEdge => r.temp_edge_c.map(f64::from),
            Self::TempJunction => r.temp_junction_c.map(f64::from),
            Self::TempMem => r.temp_mem_c.map(f64::from),
            Self::FanRpm => r.fan_rpm.map(f64::from),
            Self::FanPercent => r.fan_percent.map(f64::from),
            Self::GpuBusy => r.gpu_busy_percent.map(f64::from),
            Self::MemBusy => r.mem_busy_percent.map(f64::from),
            Self::VramUsed => r.vram_used_mib.map(|v| v as f64),
            Self::VramPercent => match (r.vram_used_mib, r.vram_total_mib) {
                (Some(used), Some(total)) if total > 0 => Some(used as f64 * 100.0 / total as f64),
                _ => None,
            },
            Self::GttUsed => r.gtt_used_mib.map(|v| v as f64),
            Self::Power => r.power_w.map(f64::from),
        }
    }
}

/// Minimum, maximum and average of a metric.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub last: f64,
    sum: f64,
    count: u64,
}

impl Stats {
    fn new(value: f64) -> Self {
        Self {
            min: value,
            max: value,
            last: value,
            sum: value,
            count: 1,
        }
    }

    fn add(&mut self, value: f64) {
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        self.last = value;
        self.sum += value;
        self.count += 1;
    }

    pub fn average(&self) -> f64 {
        self.sum / self.count as f64
    }

    /// Number of readings.
    pub fn count(&self) -> u64 {
        self.count
    }
}

#[derive(Debug, Clone)]
struct Sample {
    at: Instant,
    readings: Readings,
}

/// Readings of the last `window`, plus statistics since the start.
#[derive(Debug, Clone)]
pub struct History {
    window: Duration,
    start: Option<Instant>,
    samples: VecDeque<Sample>,
    stats: [Option<Stats>; Metric::ALL.len()],
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_WINDOW)
    }
}

impl History {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            start: None,
            samples: VecDeque::new(),
            stats: [None; Metric::ALL.len()],
        }
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    /// Changes the time range; older samples are dropped at the next [`push`](Self::push).
    pub fn set_window(&mut self, window: Duration) {
        self.window = window;
    }

    /// Adds readings taken now.
    pub fn push(&mut self, readings: Readings) {
        self.push_at(Instant::now(), readings);
    }

    /// Adds readings taken at `at`. A time earlier than the last sample is moved to it, so
    /// samples stay in order.
    pub fn push_at(&mut self, at: Instant, readings: Readings) {
        let at = self.samples.back().map_or(at, |last| at.max(last.at));
        self.start.get_or_insert(at);

        for (slot, metric) in self.stats.iter_mut().zip(Metric::ALL) {
            if let Some(value) = metric.value(&readings).filter(|v| v.is_finite()) {
                match slot {
                    Some(stats) => stats.add(value),
                    None => *slot = Some(Stats::new(value)),
                }
            }
        }

        self.samples.push_back(Sample { at, readings });
        while let Some(first) = self.samples.front() {
            if at.duration_since(first.at) > self.window || self.samples.len() > MAX_SAMPLES {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    /// Forgets the samples and the statistics.
    pub fn clear(&mut self) {
        *self = Self::new(self.window);
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The most recent readings.
    pub fn latest(&self) -> Option<&Readings> {
        self.samples.back().map(|s| &s.readings)
    }

    /// `(seconds since the first sample, value)` for each sample in the window that has the
    /// metric, oldest first. The time axis stays the same as the window scrolls.
    pub fn series(&self, metric: Metric) -> Vec<[f64; 2]> {
        let Some(start) = self.start else {
            return Vec::new();
        };
        self.samples
            .iter()
            .filter_map(|s| {
                let value = metric.value(&s.readings)?;
                Some([s.at.duration_since(start).as_secs_f64(), value])
            })
            .collect()
    }

    /// Statistics since the start (or the last [`clear`](Self::clear)); `None` when the metric
    /// was never available.
    pub fn stats(&self, metric: Metric) -> Option<Stats> {
        let index = Metric::ALL.iter().position(|&m| m == metric)?;
        self.stats[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings(temp: f32, busy: u32) -> Readings {
        Readings {
            temp_edge_c: Some(temp),
            gpu_busy_percent: Some(busy),
            vram_used_mib: Some(1024),
            vram_total_mib: Some(4096),
            ..Readings::default()
        }
    }

    #[test]
    fn metrics_cover_all() {
        for (i, metric) in Metric::ALL.iter().enumerate() {
            assert_eq!(Metric::ALL.iter().position(|m| m == metric), Some(i));
            assert!(!metric.label().is_empty());
        }
        let r = readings(45.0, 12);
        assert_eq!(Metric::VramPercent.value(&r), Some(25.0));
        assert_eq!(Metric::Power.value(&r), None);
        assert_eq!(Metric::TempEdge.unit().symbol(), "°C");
    }

    #[test]
    fn window_drops_old_samples() {
        let t0 = Instant::now();
        let mut h = History::new(Duration::from_secs(10));
        for s in 0..=20 {
            h.push_at(t0 + Duration::from_secs(s), readings(40.0 + s as f32, 0));
        }
        // Samples from 10 s to 20 s are kept.
        assert_eq!(h.len(), 11);
        let series = h.series(Metric::TempEdge);
        assert_eq!(series.first(), Some(&[10.0, 50.0]));
        assert_eq!(series.last(), Some(&[20.0, 60.0]));
        assert_eq!(h.latest().and_then(|r| r.temp_edge_c), Some(60.0));
    }

    #[test]
    fn stats_cover_the_whole_session() {
        let t0 = Instant::now();
        let mut h = History::new(Duration::from_secs(1));
        for (s, temp) in [50.0, 40.0, 60.0, 50.0].into_iter().enumerate() {
            h.push_at(t0 + Duration::from_secs(s as u64), readings(temp, 10));
        }
        assert_eq!(h.len(), 2);
        let stats = h.stats(Metric::TempEdge).unwrap();
        assert_eq!((stats.min, stats.max, stats.last), (40.0, 60.0, 50.0));
        assert_eq!(stats.average(), 50.0);
        assert_eq!(stats.count(), 4);
        assert_eq!(h.stats(Metric::Power), None);

        h.clear();
        assert!(h.is_empty());
        assert_eq!(h.stats(Metric::TempEdge), None);
        assert!(h.series(Metric::TempEdge).is_empty());
    }

    #[test]
    fn missing_values_and_clock_going_back() {
        let t0 = Instant::now() + Duration::from_secs(100);
        let mut h = History::new(Duration::from_secs(60));
        h.push_at(t0, readings(45.0, 1));
        h.push_at(t0, Readings::default());
        h.push_at(t0 - Duration::from_secs(5), readings(46.0, 2));
        assert_eq!(h.len(), 3);
        assert_eq!(h.series(Metric::TempEdge), [[0.0, 45.0], [0.0, 46.0]]);
        assert_eq!(h.stats(Metric::GpuBusy).map(|s| s.count()), Some(2));
    }
}
