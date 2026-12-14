//! Editing a fan curve: the points of a profile before they are saved.

use radeon_profile_core::fan::{FanCurve, FanPoint};

/// Temperatures and speeds a point can take, as in the C++ editor.
pub const MAX_TEMP_C: u32 = 100;
pub const MAX_PERCENT: u32 = 100;

/// Points sorted by temperature, with distinct temperatures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurveDraft {
    points: Vec<FanPoint>,
}

impl CurveDraft {
    pub fn from_curve(curve: &FanCurve) -> Self {
        Self {
            points: curve.points().to_vec(),
        }
    }

    pub fn points(&self) -> &[FanPoint] {
        &self.points
    }

    pub fn to_curve(&self) -> Option<FanCurve> {
        FanCurve::new(self.points.clone()).ok()
    }

    /// Moves a point, keeping it between its neighbours so the order does not change.
    pub fn move_point(&mut self, index: usize, temp_c: f64, percent: f64) {
        if index >= self.points.len() {
            return;
        }
        let low = match index {
            0 => 0,
            i => self.points[i - 1].temp_c + 1,
        };
        let high = self
            .points
            .get(index + 1)
            .map_or(MAX_TEMP_C, |next| next.temp_c - 1);
        self.points[index] = FanPoint::new(
            clamp_round(temp_c, low, high.max(low)),
            clamp_round(percent, 0, MAX_PERCENT),
        );
    }

    /// Adds a point; `None` when its temperature is already used.
    pub fn add_point(&mut self, temp_c: f64, percent: f64) -> Option<usize> {
        let point = FanPoint::new(
            clamp_round(temp_c, 0, MAX_TEMP_C),
            clamp_round(percent, 0, MAX_PERCENT),
        );
        let index = match self
            .points
            .binary_search_by_key(&point.temp_c, |p| p.temp_c)
        {
            Ok(_) => return None,
            Err(index) => index,
        };
        self.points.insert(index, point);
        Some(index)
    }

    /// Removes a point, unless it is the last one.
    pub fn remove_point(&mut self, index: usize) {
        if self.points.len() > 1 && index < self.points.len() {
            self.points.remove(index);
        }
    }

    /// Index of the point closest to `target`, by the `distance` function.
    pub fn nearest(&self, distance: impl Fn(&FanPoint) -> f32) -> Option<(usize, f32)> {
        self.points
            .iter()
            .enumerate()
            .map(|(i, p)| (i, distance(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

fn clamp_round(value: f64, min: u32, max: u32) -> u32 {
    if value.is_nan() {
        return min;
    }
    (value.round().max(0.0) as u32).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> CurveDraft {
        CurveDraft::from_curve(
            &FanCurve::new(vec![
                FanPoint::new(40, 20),
                FanPoint::new(60, 50),
                FanPoint::new(80, 100),
            ])
            .unwrap(),
        )
    }

    #[test]
    fn moving_stays_between_neighbours() {
        let mut d = draft();
        d.move_point(1, 95.0, 120.0);
        assert_eq!(d.points()[1], FanPoint::new(79, 100));
        d.move_point(1, 10.0, -5.0);
        assert_eq!(d.points()[1], FanPoint::new(41, 0));
        d.move_point(0, -3.0, 33.4);
        assert_eq!(d.points()[0], FanPoint::new(0, 33));
        d.move_point(2, 250.0, f64::NAN);
        assert_eq!(d.points()[2], FanPoint::new(100, 0));
        d.move_point(7, 1.0, 1.0);
        assert!(d.to_curve().is_some());
    }

    #[test]
    fn adding_and_removing() {
        let mut d = draft();
        assert_eq!(d.add_point(50.2, 30.0), Some(1));
        assert_eq!(d.points()[1], FanPoint::new(50, 30));
        assert_eq!(d.add_point(60.0, 10.0), None);
        d.remove_point(1);
        assert_eq!(d, draft());

        let mut single = CurveDraft::from_curve(&FanCurve::default());
        single.remove_point(0);
        single.remove_point(0);
        assert_eq!(single.points().len(), 1);
    }

    #[test]
    fn nearest_point() {
        let d = draft();
        let (index, distance) = d.nearest(|p| (p.temp_c as f32 - 58.0).abs()).unwrap();
        assert_eq!((index, distance), (1, 2.0));
    }
}
