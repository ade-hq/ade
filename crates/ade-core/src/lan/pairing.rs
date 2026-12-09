//! The one pairing code in force (core IPC §4.7). It stops a stranger on the same network, a
//! guest's phone or a neighbour on shared Wi-Fi, from pairing by guessing: six digits, five
//! attempts, five minutes, one use.

use crate::store::Millis;

pub(crate) const CODE_LIFETIME_MS: Millis = 5 * 60 * 1000;
pub(crate) const CODE_ATTEMPTS: u8 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PairingCode {
    pub(crate) code: String,
    pub(crate) expires_at: Millis,
    pub(crate) attempts_left: u8,
}

/// Why a code was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// No code in force: none was shown, it was used, or its attempts ran out.
    None,
    Expired,
    Wrong {
        attempts_left: u8,
    },
}

#[derive(Debug, Default)]
pub(crate) struct Pairings {
    current: Option<PairingCode>,
}

impl Pairings {
    /// A new code replaces the one in force. `random` is any uniformly random number below
    /// 1,000,000.
    pub(crate) fn issue(&mut self, now: Millis, random: u32) -> PairingCode {
        let code = PairingCode {
            code: format!("{:06}", random % 1_000_000),
            expires_at: now + CODE_LIFETIME_MS,
            attempts_left: CODE_ATTEMPTS,
        };
        self.current = Some(code.clone());
        code
    }

    /// The code in force; an expired code is dropped.
    pub(crate) fn current(&mut self, now: Millis) -> Option<&PairingCode> {
        if self
            .current
            .as_ref()
            .is_some_and(|code| now >= code.expires_at)
        {
            self.current = None;
        }
        self.current.as_ref()
    }

    /// Spends one attempt. A match ends the code; so does the last wrong attempt.
    pub(crate) fn redeem(&mut self, supplied: &str, now: Millis) -> Result<(), Refusal> {
        let Some(current) = self.current.as_mut() else {
            return Err(Refusal::None);
        };
        if now >= current.expires_at {
            self.current = None;
            return Err(Refusal::Expired);
        }
        if current.code == supplied {
            self.current = None;
            return Ok(());
        }
        current.attempts_left = current.attempts_left.saturating_sub(1);
        let attempts_left = current.attempts_left;
        if attempts_left == 0 {
            self.current = None;
        }
        Err(Refusal::Wrong { attempts_left })
    }

    pub(crate) fn clear(&mut self) {
        self.current = None;
    }
}

/// A uniformly random number below 1,000,000 from the OS.
pub(crate) fn random_code_number() -> Result<u32, getrandom::Error> {
    // 4,294,000,000 is the largest multiple of 1,000,000 below 2^32: rejecting the rest keeps
    // every code equally likely.
    loop {
        let mut bytes = [0; 4];
        getrandom::fill(&mut bytes)?;
        let value = u32::from_le_bytes(bytes);
        if value < 4_294_000_000 {
            return Ok(value % 1_000_000);
        }
    }
}
