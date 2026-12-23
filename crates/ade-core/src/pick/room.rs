//! How full a window may be (pick.md, "The two bounds of room").

const START_PERCENT: u8 = 98;
const MOVE_PERCENT: u8 = 90;

/// What an account is chosen for. The caller says it: the intent alone does not show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// A new session, or the same session back on its own account.
    Start,
    /// Another account for a session that runs or ran elsewhere.
    Move,
}

/// The saved `limit_room_percent`, or nothing saved: only then the two bounds differ.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Room(pub Option<u8>);

impl Room {
    /// Whether a window with this use has no room. By default the start bound itself is already
    /// full, and the move bound and a saved value still have room.
    pub fn full(self, purpose: Purpose, used: f64) -> bool {
        match (self.0, purpose) {
            (Some(saved), _) => used > f64::from(saved),
            (None, Purpose::Start) => used >= f64::from(START_PERCENT),
            (None, Purpose::Move) => used > f64::from(MOVE_PERCENT),
        }
    }

    pub fn percent(self, purpose: Purpose) -> u8 {
        self.0.unwrap_or(match purpose {
            Purpose::Start => START_PERCENT,
            Purpose::Move => MOVE_PERCENT,
        })
    }
}
