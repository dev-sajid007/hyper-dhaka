use crate::{Input, MAX_ABS_YAW};

/// Tolerance for float rounding on axis values.
const AXIS_EPSILON: f32 = 1e-3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    #[error("seq must be >= 1")]
    ZeroSeq,
    #[error("non-finite value in {0}")]
    NonFinite(&'static str),
    #[error("{0} out of bounds")]
    OutOfBounds(&'static str),
}

impl Input {
    /// Stateless checks: finite values and bounds. Sequence ordering and rate
    /// limits are per-session concerns handled by the network layer.
    pub fn validate(&self) -> Result<(), InputError> {
        if self.seq == 0 {
            return Err(InputError::ZeroSeq);
        }
        for (name, v) in [("moveX", self.move_x), ("moveZ", self.move_z), ("yaw", self.yaw)] {
            if !v.is_finite() {
                return Err(InputError::NonFinite(name));
            }
        }
        if self.move_x.abs() > 1.0 + AXIS_EPSILON {
            return Err(InputError::OutOfBounds("moveX"));
        }
        if self.move_z.abs() > 1.0 + AXIS_EPSILON {
            return Err(InputError::OutOfBounds("moveZ"));
        }
        if self.yaw.abs() > MAX_ABS_YAW {
            return Err(InputError::OutOfBounds("yaw"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Input {
        Input { seq: 1, move_x: 0.5, move_z: -1.0, yaw: 3.0, jump: false, sprint: true, interact: false, talk: false }
    }

    #[test]
    fn accepts_valid_input() {
        assert_eq!(input().validate(), Ok(()));
    }

    #[test]
    fn rejects_non_finite_values() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(matches!(Input { move_x: bad, ..input() }.validate(), Err(InputError::NonFinite("moveX"))));
            assert!(matches!(Input { move_z: bad, ..input() }.validate(), Err(InputError::NonFinite("moveZ"))));
            assert!(matches!(Input { yaw: bad, ..input() }.validate(), Err(InputError::NonFinite("yaw"))));
        }
    }

    #[test]
    fn rejects_out_of_bounds_values() {
        assert_eq!(Input { move_x: 1.5, ..input() }.validate(), Err(InputError::OutOfBounds("moveX")));
        assert_eq!(Input { move_z: -2.0, ..input() }.validate(), Err(InputError::OutOfBounds("moveZ")));
        assert_eq!(Input { yaw: 100.0, ..input() }.validate(), Err(InputError::OutOfBounds("yaw")));
        assert_eq!(Input { seq: 0, ..input() }.validate(), Err(InputError::ZeroSeq));
    }
}
