//! The faster position rate, `position_rate` (spec page `position-rate`,
//! 0.1.0 draft).
//!
//! A client granted `position_rate` sends its positions every
//! [`Capabilities::position_rate`](super::Capabilities::position_rate) ticks
//! instead of the arena's `Misc:SendPositionDelay`, when that is shorter. The
//! settings packet is unchanged, so classic clients keep the arena's rate.
//!
//! A server limits who receives the extra positions: only recipients that hold
//! the capability and see the sender on screen get every packet. Everyone else
//! gets a plain position from a fast sender only when [`Thinner::due`] says so,
//! at most one per classic interval on a fixed grid of slots.
//!
//! ```
//! use oss_proto::ext::rate::Thinner;
//!
//! let mut t = Thinner::default();
//! // a sender every 5 ticks, a classic interval of 10
//! let due: Vec<bool> = [0, 5, 10, 15].iter().map(|&time| t.due(time, 10, false)).collect();
//! assert_eq!(due, [true, false, true, false]);
//! ```

/// One fast sender's thinning state: the last slot passed to classic and
/// radar-only recipients.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Thinner {
    last_slot: Option<u32>,
}

impl Thinner {
    /// Whether a packet with client time `time` (ticks) goes to classic and
    /// radar-only recipients, given the classic interval in ticks (0 is
    /// treated as 1). `always` marks a packet that is never thinned (one with
    /// a weapon, or one sent to every player); it is due and takes its slot.
    pub fn due(&mut self, time: u32, classic_interval: u16, always: bool) -> bool {
        let slot = time / u32::from(classic_interval.max(1));
        let due = always || self.last_slot != Some(slot);
        if due {
            self.last_slot = Some(slot);
        }
        due
    }

    /// Forgets the last slot, so the next packet is due (for example after
    /// the sender changes arena).
    pub fn reset(&mut self) {
        self.last_slot = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_keeps_one_per_slot() {
        let mut t = Thinner::default();
        let due: alloc::vec::Vec<bool> = [1000, 1004, 1009, 1013, 1018, 1022]
            .iter()
            .map(|&x| t.due(x, 10, false))
            .collect();
        assert_eq!(due, [true, false, false, true, false, true]);
    }

    #[test]
    fn zero_interval_is_one_tick() {
        let mut t = Thinner::default();
        assert!(t.due(5, 0, false));
        assert!(t.due(6, 0, false));
        assert!(!t.due(6, 0, false));
    }

    #[test]
    fn reset_makes_the_next_packet_due() {
        let mut t = Thinner::default();
        assert!(t.due(3, 10, false));
        assert!(!t.due(4, 10, false));
        t.reset();
        assert!(t.due(5, 10, false));
    }
}
