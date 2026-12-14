//! Custom fan curves: fan speed as a function of temperature.

use crate::error::{Error, Result};

/// Highest temperature accepted in a curve, in °C.
pub const MAX_TEMP_C: u32 = 120;

/// One step of a curve: at `temp_c`, run the fan at `percent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanPoint {
    pub temp_c: u32,
    pub percent: u32,
}

impl FanPoint {
    pub const fn new(temp_c: u32, percent: u32) -> Self {
        Self { temp_c, percent }
    }
}

/// Points sorted by temperature. Between two points the speed is interpolated linearly;
/// below the first point and above the last one it stays at their speed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanCurve {
    points: Vec<FanPoint>,
}

impl FanCurve {
    /// Needs at least one point, distinct temperatures up to [`MAX_TEMP_C`] and speeds up to 100 %.
    pub fn new(mut points: Vec<FanPoint>) -> Result<Self> {
        if points.is_empty() {
            return Err(Error::invalid("fan curve", "it has no points"));
        }
        points.sort_by_key(|p| p.temp_c);
        for p in &points {
            if p.temp_c > MAX_TEMP_C {
                return Err(Error::invalid(
                    "fan curve",
                    format!("{} °C is above {MAX_TEMP_C} °C", p.temp_c),
                ));
            }
            if p.percent > 100 {
                return Err(Error::invalid(
                    "fan curve",
                    format!("{} % is above 100 %", p.percent),
                ));
            }
        }
        if let Some(pair) = points.windows(2).find(|w| w[0].temp_c == w[1].temp_c) {
            return Err(Error::invalid(
                "fan curve",
                format!("{} °C appears twice", pair[0].temp_c),
            ));
        }
        Ok(Self { points })
    }

    pub fn points(&self) -> &[FanPoint] {
        &self.points
    }

    /// Fan speed, in percent, for a temperature.
    pub fn percent_at(&self, temp_c: f32) -> f32 {
        let (first, last) = match (self.points.first(), self.points.last()) {
            (Some(first), Some(last)) => (first, last),
            _ => return 100.0, // unreachable: `new` refuses empty curves
        };
        if temp_c <= first.temp_c as f32 {
            return first.percent as f32;
        }
        if temp_c >= last.temp_c as f32 {
            return last.percent as f32;
        }
        let Some(pair) = self.points.windows(2).find(|w| temp_c < w[1].temp_c as f32) else {
            return last.percent as f32;
        };
        let (low, high) = (pair[0], pair[1]);
        let slope =
            (high.percent as f32 - low.percent as f32) / (high.temp_c as f32 - low.temp_c as f32);
        low.percent as f32 + slope * (temp_c - low.temp_c as f32)
    }
}

impl Default for FanCurve {
    /// The default curve of the C++ version: 35 % up to 40 °C, rising to 100 % at 65 °C.
    fn default() -> Self {
        Self {
            points: vec![FanPoint::new(40, 35), FanPoint::new(65, 100)],
        }
    }
}

/// Applies a curve to successive temperature readings.
///
/// The speed follows rising temperatures at once. When the temperature falls, it only changes
/// once the temperature is `hysteresis_c` below the one the last speed was computed for, so
/// the fan does not oscillate around a step.
#[derive(Debug, Clone)]
pub struct FanController {
    curve: FanCurve,
    hysteresis_c: f32,
    reference_c: Option<f32>,
}

impl FanController {
    pub fn new(curve: FanCurve, hysteresis_c: f32) -> Self {
        Self {
            curve,
            hysteresis_c: hysteresis_c.max(0.0),
            reference_c: None,
        }
    }

    pub fn curve(&self) -> &FanCurve {
        &self.curve
    }

    /// Returns the new fan speed in percent, or `None` when it should not change.
    /// The first reading always gives a speed.
    pub fn update(&mut self, temp_c: f32) -> Option<f32> {
        if let Some(reference) = self.reference_c
            && (temp_c == reference
                || (temp_c < reference && reference - temp_c < self.hysteresis_c))
        {
            return None;
        }
        self.reference_c = Some(temp_c);
        Some(self.curve.percent_at(temp_c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(points: &[(u32, u32)]) -> FanCurve {
        FanCurve::new(points.iter().map(|&(t, p)| FanPoint::new(t, p)).collect()).unwrap()
    }

    #[test]
    fn interpolation() {
        let c = curve(&[(65, 100), (40, 35), (50, 50)]);
        assert_eq!(c.points()[0], FanPoint::new(40, 35));
        assert_eq!(c.percent_at(0.0), 35.0);
        assert_eq!(c.percent_at(40.0), 35.0);
        assert_eq!(c.percent_at(45.0), 42.5);
        assert_eq!(c.percent_at(50.0), 50.0);
        assert_eq!(c.percent_at(57.5), 75.0);
        assert_eq!(c.percent_at(65.0), 100.0);
        assert_eq!(c.percent_at(90.0), 100.0);
    }

    #[test]
    fn single_point() {
        let c = curve(&[(50, 60)]);
        assert_eq!(c.percent_at(20.0), 60.0);
        assert_eq!(c.percent_at(80.0), 60.0);
    }

    #[test]
    fn invalid_curves() {
        assert!(FanCurve::new(vec![]).is_err());
        assert!(FanCurve::new(vec![FanPoint::new(50, 101)]).is_err());
        assert!(FanCurve::new(vec![FanPoint::new(121, 50)]).is_err());
        assert!(FanCurve::new(vec![FanPoint::new(50, 40), FanPoint::new(50, 60)]).is_err());
    }

    #[test]
    fn default_curve() {
        let c = FanCurve::default();
        assert_eq!(c, curve(&[(40, 35), (65, 100)]));
    }

    #[test]
    fn hysteresis() {
        let mut fan = FanController::new(curve(&[(40, 40), (60, 60)]), 3.0);
        assert_eq!(fan.update(50.0), Some(50.0)); // first reading
        assert_eq!(fan.update(50.0), None); // unchanged
        assert_eq!(fan.update(52.0), Some(52.0)); // rising: follow at once
        assert_eq!(fan.update(50.0), None); // falling by less than 3 °C
        assert_eq!(fan.update(49.5), None); // 2.5 °C below the reference (52)
        assert_eq!(fan.update(49.0), Some(49.0)); // 3 °C below: follow
        assert_eq!(fan.update(47.0), None); // the reference is now 49
    }

    #[test]
    fn no_hysteresis_follows_every_change() {
        let mut fan = FanController::new(curve(&[(40, 40), (60, 60)]), 0.0);
        assert_eq!(fan.update(50.0), Some(50.0));
        assert_eq!(fan.update(49.0), Some(49.0));
    }
}
