//! Payment terms shown by a direct launch and checked against that launch's account.

use std::{
    fs, io,
    path::Path,
    sync::{Mutex, Weak, mpsc},
    time::{Instant, SystemTime},
};

use serde_json::json;

use super::{AccountRecord, Result, Service, error, extra_usage::PressedWait, not_found};
use crate::{
    agents::antigravity,
    store::Store,
    wire::{
        accounts::{
            Account, AccountBinding, AccountClient, AccountKind, AccountOverage, Payer,
            PaymentExtraCharges, PaymentGoogleCloud, PaymentPayer, PaymentTerm, PaymentTerms,
            PaymentTermsChanged,
        },
        common::ErrorCode,
    },
};

const CONFIRM: &str = "This start may cost money. Confirm it in the adehq window.";
const CHANGED: &str = "The payment terms changed. Confirm the start with the new terms.";

#[derive(Clone, Copy)]
struct AntigravitySettings {
    credits: Option<bool>,
    google_cloud: Option<bool>,
}

impl AntigravitySettings {
    const UNREADABLE: Self = Self {
        credits: None,
        google_cloud: None,
    };

    fn read(account_home: &Path, owner_home: &Path) -> Self {
        Self {
            credits: super::agy_usage::credits_at(account_home).ok(),
            google_cloud: antigravity::adc_enabled(owner_home).ok(),
        }
    }
}

fn supported(client: AccountClient) -> bool {
    matches!(
        client,
        AccountClient::Antigravity | AccountClient::ClaudeCode | AccountClient::Codex
    )
}

fn terms(row: &AccountRecord, settings: Option<AntigravitySettings>) -> PaymentTerms {
    let account = &row.account;
    let payer = if account.has_no_plan() {
        PaymentPayer::Key
    } else if matches!(account.payer(), Payer::Untold | Payer::Token) {
        PaymentPayer::Unverified
    } else {
        PaymentPayer::Subscription
    };
    let answer = if settings.is_some_and(|settings| settings.credits == Some(false)) {
        row.charges.person(account)
    } else {
        account.overage
    };
    let saved = match answer {
        AccountOverage::None => PaymentExtraCharges::None,
        AccountOverage::Possible => PaymentExtraCharges::Possible,
        AccountOverage::Unknown => PaymentExtraCharges::Unchecked,
    };
    let extra_charges = if payer == PaymentPayer::Key {
        PaymentExtraCharges::None
    } else {
        match settings.map(|settings| settings.credits) {
            Some(Some(true)) => PaymentExtraCharges::Possible,
            Some(None) => PaymentExtraCharges::Unreadable,
            _ => saved,
        }
    };
    let google_cloud = settings.map(|settings| match settings.google_cloud {
        Some(true) => PaymentGoogleCloud::On,
        Some(false) => PaymentGoogleCloud::Off,
        None => PaymentGoogleCloud::Unreadable,
    });
    PaymentTerms {
        account_id: Some(account.id.clone()),
        payer,
        extra_charges,
        google_cloud,
    }
}

pub(super) fn show(service: &Service, row: &mut AccountRecord) {
    let account = &row.account;
    if !supported(account.client) {
        return;
    }
    let settings = (account.client == AccountClient::Antigravity && !account.has_no_plan())
        .then(|| AntigravitySettings::read(row.canonical.as_path(), service.platform.paths.home()));
    let payment_terms = terms(row, settings);
    row.account.antigravity_google_cloud =
        payment_terms.google_cloud == Some(PaymentGoogleCloud::On);
    row.account.payment_terms = Some(payment_terms);
}

fn changed(shown: &PaymentTerms, current: &PaymentTerms) -> Vec<PaymentTerm> {
    let mut changed = Vec::new();
    if shown.account_id.is_some() && shown.account_id != current.account_id {
        changed.push(PaymentTerm::Account);
    }
    if shown.payer != current.payer && current.payer != PaymentPayer::Subscription {
        changed.push(PaymentTerm::Payer);
    }
    if shown.extra_charges != current.extra_charges
        && current.extra_charges != PaymentExtraCharges::None
    {
        changed.push(PaymentTerm::ExtraCharges);
    }
    if shown.google_cloud != current.google_cloud
        && matches!(
            current.google_cloud,
            Some(PaymentGoogleCloud::On | PaymentGoogleCloud::Unreadable)
        )
    {
        changed.push(PaymentTerm::GoogleCloud);
    }
    changed
}

fn compare(shown: Option<&PaymentTerms>, current: PaymentTerms, account: &Account) -> Result<()> {
    match shown {
        Some(shown) => {
            let changed = changed(shown, &current);
            if changed.is_empty() {
                return Ok(());
            }
            let mut refusal = error(
                ErrorCode::Conflict,
                CHANGED,
                true,
                json!({"reason": "payment_terms_changed"}),
            );
            refusal.details.extend(super::object(PaymentTermsChanged {
                payment_terms: current,
                account_label: account.label.clone(),
                changed,
            }));
            Err(refusal)
        }
        None if account.client == AccountClient::Antigravity
            && (current.payer != PaymentPayer::Subscription
                || current.extra_charges != PaymentExtraCharges::None
                || current.google_cloud != Some(PaymentGoogleCloud::Off)) =>
        {
            Err(error(
                ErrorCode::AccountUnusable,
                CONFIRM,
                false,
                json!({"reason": "payment_terms_required", "account_id": account.id}),
            ))
        }
        None => Ok(()),
    }
}

/// The account and the settings that were read for this press. Reuse the observation under the
/// store lock, while checking the stored account again at admission.
pub(crate) struct Check {
    row: AccountRecord,
    observation: Option<Observation>,
    shown: Option<PaymentTerms>,
}

impl Check {
    pub(crate) fn read(
        service: &Service,
        db: &Mutex<Store>,
        binding: Option<&AccountBinding>,
        shown: Option<&PaymentTerms>,
        wait: &PressedWait,
    ) -> Result<Option<Self>> {
        let Some(binding) = binding.filter(|binding| {
            supported(binding.client)
                && (shown.is_some() || binding.client == AccountClient::Antigravity)
        }) else {
            return Ok(None);
        };
        let mut row = super::get(&db.lock().expect("store poisoned"), &binding.account_id)?;
        service.shows_a_key(&mut row);
        let observation = reads_settings(&row)
            .then(|| wait.with_time(|until| read_until(service, &row, until)))
            .flatten();
        let settings = reads_settings(&row).then(|| {
            observation
                .as_ref()
                .map_or(AntigravitySettings::UNREADABLE, |read| read.settings)
        });
        compare(shown, terms(&row, settings), &row.account)?;
        Ok(Some(Self {
            row,
            observation,
            shown: shown.cloned(),
        }))
    }

    pub(crate) fn prepared(&self, kind: AccountKind) -> Result<()> {
        if kind == self.row.account.kind {
            return Ok(());
        }
        Err(pick_changed(&self.row.account.id))
    }

    pub(crate) fn recheck(&self, service: &Service, db: &Store) -> Result<()> {
        let id = &self.row.account.id;
        let mut row = super::get(db, id)?;
        service.shows_a_key(&mut row);
        if row.canonical != self.row.canonical || row.file_id != self.row.file_id {
            return Err(not_found("account", id));
        }
        let settings = if !reads_settings(&row) {
            None
        } else if let Some(read) = &self.observation {
            let (credits, cloud) = revisions(service, &row);
            if credits != read.credits || cloud != read.cloud {
                return Err(pick_changed(id));
            }
            Some(read.settings)
        } else {
            Some(AntigravitySettings::UNREADABLE)
        };
        compare(self.shown.as_ref(), terms(&row, settings), &row.account)?;
        self.prepared(row.account.kind)
    }
}

fn pick_changed(id: &str) -> crate::wire::common::Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The account pick changed before launch",
        true,
        json!({"reason": "pick_state_changed", "account_id": id}),
    )
}

fn reads_settings(row: &AccountRecord) -> bool {
    row.account.client == AccountClient::Antigravity && !row.account.has_no_plan()
}

#[derive(Eq, PartialEq)]
enum Revision {
    Missing,
    Present(ade_platform::FileId, SystemTime, u64),
}

fn revision(service: &Service, path: &Path) -> Option<Revision> {
    match fs::metadata(path) {
        Ok(meta) => Some(Revision::Present(
            service.platform.paths.file_id(path).ok()?,
            meta.modified().ok()?,
            meta.len(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Revision::Missing),
        Err(_) => None,
    }
}

fn revisions(service: &Service, row: &AccountRecord) -> (Option<Revision>, Option<Revision>) {
    (
        revision(service, &row.canonical.as_path().join("settings.json")),
        revision(
            service,
            &service
                .platform
                .paths
                .home()
                .join(".gemini/config/config.json"),
        ),
    )
}

struct Observation {
    settings: AntigravitySettings,
    credits: Option<Revision>,
    cloud: Option<Revision>,
}

fn read_until(service: &Service, row: &AccountRecord, until: Instant) -> Option<Observation> {
    let service = service.self_weak.get().and_then(Weak::upgrade)?;
    let runtime = service.runtime_handle.get()?.clone();
    let row = row.clone();
    let (done, reply) = mpsc::sync_channel(1);
    runtime.spawn_blocking(move || {
        if Instant::now() >= until || service.require_account_home(&row).is_err() {
            return;
        }
        let (credits, cloud) = revisions(&service, &row);
        let mut settings =
            AntigravitySettings::read(row.canonical.as_path(), service.platform.paths.home());
        let (credits_after, cloud_after) = revisions(&service, &row);
        if credits.is_none() || credits != credits_after {
            settings.credits = None;
        }
        if cloud.is_none() || cloud != cloud_after {
            settings.google_cloud = None;
        }
        let _ = done.send(Observation {
            settings,
            credits: credits_after,
            cloud: cloud_after,
        });
    });
    reply
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .ok()
}
