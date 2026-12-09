//! The pairing offer in force (core IPC §4.8): the QR link's secret, which nobody can guess, and
//! the 6-digit code for typing with the LAN rules. A public relay lets any stranger who learns the
//! endpoint id try to pair, so the link carries 128 random bits and the code keeps its 5 attempts.
//! Either one pairs one device and ends both.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use qrcode::{Color, EcLevel, QrCode};
use subtle::ConstantTimeEq;

use crate::{
    lan::pairing::{self, Pairings},
    store::Millis,
    supervisor::timestamp,
    wire::remote::{Offer, PairArgs},
};

pub(crate) const LINK_LIFETIME_MS: Millis = 10 * 60 * 1000;
const SECRET_BYTES: usize = 16;

/// Why a pairing was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// No offer in force, or the code in particular: none was shown, it was used, or its
    /// attempts ran out.
    None,
    Expired,
    /// `attempts_left` is the code's; a wrong secret spends nothing.
    Wrong {
        attempts_left: Option<u8>,
    },
}

#[derive(Default)]
pub(crate) struct Offers {
    current: Option<Link>,
    code: Pairings,
}

struct Link {
    secret: String,
    link: String,
    qr: Vec<String>,
    expires_at: Millis,
}

impl Offers {
    /// A new offer replaces the one in force. `code` is any uniformly random number below
    /// 1,000,000.
    pub(crate) fn issue(
        &mut self,
        now: Millis,
        secret: String,
        link: String,
        qr: Vec<String>,
        code: u32,
    ) -> Offer {
        self.current = Some(Link {
            secret,
            link,
            qr,
            expires_at: now + LINK_LIFETIME_MS,
        });
        self.code.issue(now, code);
        self.view(now).expect("the offer just issued")
    }

    /// The offer in force; an expired one is dropped.
    pub(crate) fn view(&mut self, now: Millis) -> Option<Offer> {
        if self
            .current
            .as_ref()
            .is_some_and(|link| now >= link.expires_at)
        {
            self.clear();
        }
        let link = self.current.as_ref()?;
        let code = self.code.current(now);
        Some(Offer {
            link: link.link.clone(),
            qr: link.qr.clone(),
            expires_at: timestamp(link.expires_at),
            code: code.map(|code| code.code.clone()),
            code_expires_at: code.map(|code| timestamp(code.expires_at)),
            attempts_left: code.map_or(0, |code| code.attempts_left),
        })
    }

    /// Spends the secret or one attempt of the code. A match ends the whole offer.
    pub(crate) fn redeem(&mut self, args: &PairArgs, now: Millis) -> Result<(), Refusal> {
        let redeemed = match (&args.secret, &args.code) {
            (Some(secret), _) => {
                let Some(link) = &self.current else {
                    return Err(Refusal::None);
                };
                if now >= link.expires_at {
                    self.clear();
                    return Err(Refusal::Expired);
                }
                if !bool::from(link.secret.as_bytes().ct_eq(secret.as_bytes())) {
                    return Err(Refusal::Wrong {
                        attempts_left: None,
                    });
                }
                Ok(())
            }
            (None, Some(code)) => self
                .code
                .redeem(code, now)
                .map_err(|refusal| match refusal {
                    pairing::Refusal::None => Refusal::None,
                    pairing::Refusal::Expired => Refusal::Expired,
                    pairing::Refusal::Wrong { attempts_left } => Refusal::Wrong {
                        attempts_left: Some(attempts_left),
                    },
                }),
            (None, None) => Err(Refusal::None),
        };
        if redeemed.is_ok() {
            self.clear();
        }
        redeemed
    }

    pub(crate) fn clear(&mut self) {
        self.current = None;
        self.code.clear();
    }
}

/// A new link secret: base64url without padding of 16 bytes from the OS.
pub(crate) fn new_secret() -> Result<String, getrandom::Error> {
    let mut bytes = [0; SECRET_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The link as QR rows, error correction M, without the quiet zone: `1` is a dark module.
pub(crate) fn qr_rows(link: &str) -> Result<Vec<String>, qrcode::types::QrError> {
    let code = QrCode::with_error_correction_level(link.as_bytes(), EcLevel::M)?;
    let width = code.width();
    Ok(code
        .to_colors()
        .chunks(width)
        .map(|row| {
            row.iter()
                .map(|color| if *color == Color::Dark { '1' } else { '0' })
                .collect()
        })
        .collect())
}
