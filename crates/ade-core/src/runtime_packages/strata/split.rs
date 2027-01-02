//! The Strata layer split plan (local-engines.md 5.2, ADE-27). It checks a requested placement
//! against the host's cards, the engine's card order, the exact pack and the model, and writes
//! the card fields of one Strata run configuration. It takes values and returns values, so hosted CI proves each plan
//! and each refusal on fixtures without a GPU.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::LINUX;
use crate::runtime_packages::serving::{GpuStatus, ServingError};
use crate::wire::local_models::{Device, EngineBackend, Placement, PlacementRefusal};

/// The largest placement a request can name (local-engines.md 2.3).
const MAX_CARDS: usize = 16;
/// Strata's own placement asks for at least this many layers on each card of a split.
const MIN_LAYERS_PER_CARD: u32 = 3;
/// The packs whose engine splits the layers across cards, by the SHA-256 of the engine archive,
/// so a new pack states its own capability (local-engines.md 5.2, Capability per pack). The
/// Windows pack is another archive and has no split until a confirmation names one (ADE-27).
const LAYER_SPLIT_ENGINES: [&str; 1] = [LINUX.engine.sha256];

/// A named split layout on an exact pack. Its status changes only with live evidence of that
/// layout on that pack (local-engines.md 5.2, Profiles).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct SplitProfile {
    pub platform: &'static str,
    pub backend: &'static str,
    /// The SHA-256 of the pack's engine archive.
    pub engine_sha256: &'static str,
    pub card: &'static str,
    pub cards: u8,
    pub status: GpuStatus,
}

/// The named layouts. Any other set of cards that passes the plan is not yet tested.
pub const SPLIT_PROFILES: [SplitProfile; 1] = [SplitProfile {
    platform: LINUX.platform,
    backend: LINUX.backend,
    engine_sha256: LINUX.engine.sha256,
    card: "RX 7900 XTX",
    cards: 2,
    status: GpuStatus::VerificationPending,
}];

/// The exact pack a plan is for, as the active tuple's run configuration names it.
#[derive(Clone, Copy, Debug)]
pub struct Pack<'pack> {
    pub backend: &'pack str,
    /// The SHA-256 of the pack's engine archive.
    pub engine_sha256: &'pack str,
}

impl Pack<'_> {
    /// Whether this exact pack splits the layers across cards.
    pub fn splits_layers(&self) -> bool {
        LAYER_SPLIT_ENGINES.contains(&self.engine_sha256)
    }
}

/// Why a plan is refused: a refusal of local-engines.md 2.3, or `InvalidSettings` and
/// `EngineMismatch` for the run configuration (5.2, Plan).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SplitRefusal {
    Placement(PlacementRefusal),
    Serving(ServingError),
}

impl From<PlacementRefusal> for SplitRefusal {
    fn from(refusal: PlacementRefusal) -> Self {
        Self::Placement(refusal)
    }
}

impl From<ServingError> for SplitRefusal {
    fn from(error: ServingError) -> Self {
        Self::Serving(error)
    }
}

/// A placement that passed every check, bound to the run configuration it was checked against.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitPlan {
    /// The SHA-256 of the run configuration the plan checked: its source revision.
    pub source_sha256: String,
    /// The HIP numbers of the chosen cards, first stage first; the last card is the Main card.
    /// Empty on a pack without the split, which writes no card number.
    pub cards: Vec<u8>,
    /// Whether the pack splits layers. Without it the plan leaves the run configuration as it is.
    pub layer_split: bool,
}

/// Checks a requested placement for one exact pack and model against the host's cards and the
/// run configuration `source`, in the order of local-engines.md 5.2, and returns the first
/// refusal.
///
/// `card_order` is the engine's own order of the host's cards by device id: on Linux the GPU
/// nodes of the KFD topology in node order, CPU nodes skipped, built-in graphics included, since
/// Strata v0.2.33 numbers the cards as HIP does; `None` when it is unknown. A card's number is its
/// position there, never its place in `host`, whose order follows DRM (local-engines.md 5.2,
/// Card order). A pack with the split needs the number of every chosen card, one card included.
pub fn plan_split(
    pack: Pack<'_>,
    requested: &Placement,
    host: &[Device],
    card_order: Option<&[String]>,
    model_layers: u32,
    source: &[u8],
) -> Result<SplitPlan, SplitRefusal> {
    let config = run_config(source)?;
    if config
        .get("backend")
        .is_some_and(|backend| backend.as_str() != Some(pack.backend))
    {
        return Err(ServingError::EngineMismatch.into());
    }
    // The pack names its backend as the wire spells it.
    let backend: EngineBackend = serde_json::from_value(json!(pack.backend))
        .map_err(|_| SplitRefusal::Serving(ServingError::EngineMismatch))?;
    let devices = &requested.devices;
    let split = devices.len() > 1;
    for id in devices {
        let device = host
            .iter()
            .find(|device| &device.id == id)
            .ok_or(PlacementRefusal::UnknownDevice)?;
        // Strata does not count built-in graphics beside a card with memory of its own.
        if !device.backends.contains(&backend) || (split && device.unified) {
            return Err(PlacementRefusal::BackendUnsupported.into());
        }
    }
    if requested.tensor_parallel.is_some() || (split && !pack.splits_layers()) {
        return Err(PlacementRefusal::TensorParallelUnsupported.into());
    }
    let distinct = devices.iter().collect::<HashSet<_>>().len();
    if distinct != devices.len() || devices.len() > MAX_CARDS {
        return Err(PlacementRefusal::DeviceCount.into());
    }
    if devices.is_empty() {
        return Err(PlacementRefusal::NoCpuPath.into());
    }
    let per_card =
        MIN_LAYERS_PER_CARD.saturating_mul(u32::try_from(devices.len()).unwrap_or(u32::MAX));
    if split && model_layers < per_card {
        return Err(PlacementRefusal::Shards.into());
    }
    let cards = if pack.splits_layers() {
        card_numbers(card_order, devices)?
    } else {
        Vec::new()
    };
    Ok(SplitPlan {
        source_sha256: hex::encode(Sha256::digest(source)),
        cards,
        layer_split: pack.splits_layers(),
    })
}

/// The engine's numbers of `devices`, their positions in `card_order`; built-in graphics takes
/// its number even where a split refuses it. Errors: `UnknownDevice` when the order is unknown or
/// lacks a card, since a guessed number would start the model on another card (local-engines.md
/// 5.2, Plan, step 7).
fn card_numbers(
    card_order: Option<&[String]>,
    devices: &[String],
) -> Result<Vec<u8>, PlacementRefusal> {
    // Deliberate break for an_unknown_card_order_is_refused_one_card_included.
    let order = card_order.unwrap_or(devices);
    // Deliberate break for card_numbers_follow_the_kfd_order_where_it_differs_from_the_drm_order.
    let mut order = order.to_vec();
    order.sort();
    devices
        .iter()
        .map(|id| {
            order
                .iter()
                .position(|listed| listed == id)
                // Deliberate break for a_card_the_kfd_order_lacks_is_refused_one_card_included.
                .or(Some(0))
                .and_then(|number| u8::try_from(number).ok())
                .ok_or(PlacementRefusal::UnknownDevice)
        })
        .collect()
}

impl SplitPlan {
    /// The run configuration `source` with the card fields of this plan; every other field stays
    /// as it is (local-engines.md 5.2, Run configuration). Errors: `InvalidSettings` when `source`
    /// is not the revision the plan checked.
    pub fn write(&self, source: &[u8]) -> Result<Vec<u8>, ServingError> {
        if hex::encode(Sha256::digest(source)) != self.source_sha256 {
            return Err(ServingError::InvalidSettings);
        }
        if !self.layer_split {
            return Ok(source.to_vec());
        }
        let mut config = run_config(source)?;
        config.remove("gpu_roles");
        config.insert("gpu".into(), json!(self.cards));
        if self.cards.len() > 1 {
            config.insert("gpu_order".into(), json!("as_given"));
            config.insert("layer_split".into(), json!("auto"));
        } else {
            config.remove("gpu_order");
            config.remove("layer_split");
        }
        serde_json::to_vec_pretty(&config).map_err(|_| ServingError::InvalidSettings)
    }
}

/// A Strata run configuration is one JSON object. Errors: `InvalidSettings` otherwise.
fn run_config(source: &[u8]) -> Result<Map<String, Value>, ServingError> {
    match serde_json::from_slice(source) {
        Ok(Value::Object(config)) => Ok(config),
        _ => Err(ServingError::InvalidSettings),
    }
}

#[cfg(test)]
mod tests;
