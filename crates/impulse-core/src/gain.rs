//! Levels: limits for the user's settings, and the gain that keeps them from
//! clipping.

pub const HEADROOM_DB: (f32, f32) = (-24.0, 0.0);
pub const BASS_GAIN_DB: (f32, f32) = (-12.0, 12.0);
pub const BASS_FC_HZ: (f32, f32) = (50.0, 350.0);

pub(crate) fn clamp(value: f32, (min, max): (f32, f32)) -> f32 {
    value.clamp(min, max)
}

/// Gain applied before everything else: the user's headroom, plus automatic
/// compensation for the bass shelf's positive gain so the shelf can never
/// introduce clipping.
pub fn pre_gain_db(headroom_db: f32, compensate_shelf: bool, bass_gain_db: f32) -> f32 {
    if compensate_shelf {
        headroom_db - bass_gain_db.max(0.0)
    } else {
        headroom_db
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bass_boost_is_taken_off_the_level_but_a_cut_is_not_given_back() {
        assert_eq!(pre_gain_db(-3.0, true, 6.0), -9.0);
        assert_eq!(pre_gain_db(-3.0, true, -6.0), -3.0);
        assert_eq!(pre_gain_db(-3.0, false, 6.0), -3.0);
    }
}
