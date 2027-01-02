//! What a vLLM launch needs on each card and the share of the card it may take, so that a desktop,
//! a browser or a game opened later finds free memory (local-engines.md 5.1, Card memory). The
//! readings and the model come as values, so hosted CI proves every refusal without a GPU.

use std::fmt;
use std::fs;
use std::path::Path;

use ade_platform::{CardDriver, CardMemory, GpuMemory};
use serde::Deserialize;

use super::placement::text_config;
use crate::runtime_packages::serving::ServingError;

const GIB: u64 = 1024 * 1024 * 1024;

/// What a card launch keeps free at the start, from the two settings of local-engines.md 11.4, in
/// bytes. After its warm-up vLLM lets PyTorch take from memory that is physically free, so a request
/// can later use part of it (local-engines.md 5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptFree {
    /// On a card that has a screen, or may have one.
    pub with_screen: u64,
    /// On a card without a screen.
    pub without_screen: u64,
}

impl KeptFree {
    pub const GIB: u64 = GIB;

    fn of(self, card: &CardMemory) -> u64 {
        if card.may_have_screen {
            self.with_screen
        } else {
            self.without_screen
        }
    }
}

/// The defaults of local-engines.md 5.1, which the settings keep (11.4).
impl Default for KeptFree {
    fn default() -> Self {
        Self {
            with_screen: 4 * GIB,
            without_screen: GIB,
        }
    }
}

/// An estimate that the first run on a real card replaces: what vLLM needs beside the weights and
/// the cache. vLLM measured 0.85 to 3.27 GiB for the activation peak and the graph pool on gfx1151
/// at 4,096 tokens and allows 4 GiB itself (`_fits_in_memory_budget` in
/// `vllm/model_executor/kernels/linear/mixed_precision/rdna_hybrid_w4a16.py`, vLLM 0.34.0).
/// `BEFORE_SNAPSHOT_BYTES` is part of it.
const WORKING_BYTES: u64 = 4 * GIB;
/// A guess that the first run on a real card replaces: what vLLM allocates on a card before the
/// snapshot from which it counts its share, that is the HIP or CUDA context, the collective
/// buffers and the BLAS handles (`init_device` in `vllm/v1/worker/gpu_worker.py`, vLLM 0.34.0).
const BEFORE_SNAPSHOT_BYTES: u64 = GIB / 2;
/// True while `WORKING_BYTES` and `BEFORE_SNAPSHOT_BYTES` are not measured on a card.
const REQUIRED_IS_ESTIMATE: bool = true;

/// The context the estimate counts, as local-models.md does for every hardware profile.
const ESTIMATE_TOKENS: u64 = 4096;
/// vLLM keeps keys and values in 16-bit floats unless it is told otherwise.
const CACHE_VALUE_BYTES: u64 = 2;

/// The key-value cache of a model: every layer holds a key and a value of `key_value_heads` heads
/// for each token. Layers with a sliding window or fewer heads need less.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheShape {
    pub layers: u32,
    pub key_value_heads: u32,
    pub head_dimension: u32,
}

#[derive(Deserialize)]
struct CacheConfig {
    num_hidden_layers: u32,
    num_attention_heads: u32,
    num_key_value_heads: Option<u32>,
    head_dim: Option<u32>,
    hidden_size: Option<u32>,
}

impl CacheShape {
    /// Reads the shape from a pinned `config.json`. Errors: `InvalidSettings` when the file is not
    /// JSON or leaves the shape open.
    pub fn from_config(config: &[u8]) -> Result<Self, ServingError> {
        let config = CacheConfig::deserialize(text_config(config)?)
            .map_err(|_| ServingError::InvalidSettings)?;
        let head_dimension = config
            .head_dim
            .or_else(|| config.hidden_size?.checked_div(config.num_attention_heads));
        Ok(Self {
            layers: config.num_hidden_layers,
            // Models without grouped-query attention have one key-value head per head.
            key_value_heads: config
                .num_key_value_heads
                .unwrap_or(config.num_attention_heads),
            head_dimension: head_dimension.ok_or(ServingError::InvalidSettings)?,
        })
    }

    /// The cache of one token on each of `ranks` cards. With more ranks than heads, every rank
    /// holds a copy of one head (`ModelShape::splits_into`).
    fn bytes_per_token(self, ranks: u64) -> u64 {
        u64::from(self.layers)
            .saturating_mul(u64::from(self.key_value_heads).div_ceil(ranks))
            .saturating_mul(u64::from(self.head_dimension))
            .saturating_mul(2 * CACHE_VALUE_BYTES)
    }
}

/// What a model brings to the need of a launch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelMemory {
    pub weights_bytes: u64,
    pub cache: CacheShape,
}

impl ModelMemory {
    /// Reads a folder of verified weights: the size of all its safetensors files, which vLLM
    /// loads as they are, and the cache shape of its `config.json`. Errors: `InvalidSettings` when
    /// either is missing or unreadable.
    pub fn read(folder: &Path) -> Result<Self, ServingError> {
        let invalid = |_| ServingError::InvalidSettings;
        let cache =
            CacheShape::from_config(&fs::read(folder.join("config.json")).map_err(invalid)?)?;
        let mut weights_bytes: u64 = 0;
        for entry in fs::read_dir(folder).map_err(invalid)? {
            let path = entry.map_err(invalid)?.path();
            if path.extension().is_some_and(|kind| kind == "safetensors") {
                weights_bytes += fs::metadata(&path).map_err(invalid)?.len();
            }
        }
        if weights_bytes == 0 {
            return Err(ServingError::InvalidSettings);
        }
        Ok(Self {
            weights_bytes,
            cache,
        })
    }

    /// What a launch on `ranks` cards needs on each of them, without what is kept free.
    pub fn needed_per_card(self, ranks: u8) -> u64 {
        let ranks = u64::from(ranks.max(1));
        self.weights_bytes
            .div_ceil(ranks)
            .saturating_add(
                self.cache
                    .bytes_per_token(ranks)
                    .saturating_mul(ESTIMATE_TOKENS),
            )
            .saturating_add(WORKING_BYTES)
    }
}

/// The value of `--gpu-memory-utilization` in ten-thousandths. vLLM multiplies it with the card's
/// total memory (`request_memory` in `vllm/v1/worker/utils.py`, vLLM 0.34.0).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MemoryShare(u64);

impl MemoryShare {
    const WHOLE: u64 = 10_000;

    /// Rounded down, so that rounding never takes from what is kept free.
    fn of(card: &CardMemory, memory: GpuMemory, kept: KeptFree) -> Self {
        let budget = memory
            .available_bytes
            .saturating_sub(kept.of(card) + BEFORE_SNAPSHOT_BYTES);
        Self(budget.saturating_mul(Self::WHOLE) / memory.total_bytes.max(1))
    }
}

impl fmt::Display for MemoryShare {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}.{:04}",
            self.0 / Self::WHOLE,
            self.0 % Self::WHOLE
        )
    }
}

/// What must be free on one of the chosen cards before a launch that needs `needed` bytes on each
/// of them. `smallest_total` is the total memory of the smallest one. vLLM itself never fills a card
/// further than its own margin, `KV_CACHE_MARGIN_FLOOR_BYTES` in
/// `vllm/v1/worker/extensible_kv_cache.py` (vLLM 0.34.0), so the larger of the two is kept free.
pub fn required_free_keeping(
    needed: u64,
    card: &CardMemory,
    smallest_total: u64,
    kept: KeptFree,
) -> u64 {
    let kept = kept.of(card);
    let margin = match card.driver {
        CardDriver::Amdgpu => 3 * GIB,
        CardDriver::Nvidia => GIB,
    };
    let own = needed.saturating_add(kept.max(margin));
    // All cards take one share, and it has to hold the need on the smallest of them. So a larger
    // card has to offer the same part of its own total.
    let total = card
        .memory
        .map_or(smallest_total, |memory| memory.total_bytes);
    let counted = u128::from(needed.saturating_sub(BEFORE_SNAPSHOT_BYTES));
    let part = (counted * u128::from(total)).div_ceil(u128::from(smallest_total.max(1)));
    let shared = u64::try_from(part)
        .unwrap_or(u64::MAX)
        .saturating_add(BEFORE_SNAPSHOT_BYTES + kept);
    own.max(shared)
}

/// `required_free_keeping` with the defaults of local-engines.md 11.4.
#[cfg(test)]
pub fn required_free(needed: u64, card: &CardMemory, smallest_total: u64) -> u64 {
    required_free_keeping(needed, card, smallest_total, KeptFree::default())
}

/// The total memory of the smallest of `cards`; 0 without a reading.
pub fn smallest_total<'cards>(cards: impl IntoIterator<Item = &'cards CardMemory>) -> u64 {
    cards
        .into_iter()
        .filter_map(|card| Some(card.memory?.total_bytes))
        .min()
        .unwrap_or(0)
}

/// Refuses a model that a chosen card cannot hold even when nothing else uses the card. It does
/// not depend on what is free now, so it comes before a running server is stopped. Errors:
/// `GpuMemoryShortage`, or `GpuMemoryUnknown` for a card without a reading.
pub fn check_total_keeping(
    devices: &[String],
    cards: &[CardMemory],
    needed: u64,
    kept: KeptFree,
) -> Result<(), ServingError> {
    refuse_shortage(&chosen(devices, cards)?, needed, kept, |memory| {
        memory.total_bytes
    })
}

/// `check_total_keeping` with the defaults of local-engines.md 11.4.
#[cfg(test)]
pub fn check_total(
    devices: &[String],
    cards: &[CardMemory],
    needed: u64,
) -> Result<(), ServingError> {
    check_total_keeping(devices, cards, needed, KeptFree::default())
}

/// The share for a launch that needs `needed` bytes on each chosen card, from what is free there
/// now. vLLM takes one share for all its cards and gives each the same cache, so the smallest
/// counts. Errors: `GpuMemoryShortage` when a card has too little free memory, `GpuMemoryUnknown`
/// for a card without a reading, `InvalidSettings` without a card.
pub fn launch_share_keeping(
    devices: &[String],
    cards: &[CardMemory],
    needed: u64,
    kept: KeptFree,
) -> Result<MemoryShare, ServingError> {
    let chosen = chosen(devices, cards)?;
    refuse_shortage(&chosen, needed, kept, |memory| memory.available_bytes)?;
    chosen
        .iter()
        .map(|&(card, memory)| MemoryShare::of(card, memory, kept))
        .min()
        .ok_or(ServingError::InvalidSettings)
}

/// `launch_share_keeping` with the defaults of local-engines.md 11.4.
#[cfg(test)]
pub fn launch_share(
    devices: &[String],
    cards: &[CardMemory],
    needed: u64,
) -> Result<MemoryShare, ServingError> {
    launch_share_keeping(devices, cards, needed, KeptFree::default())
}

fn chosen<'cards>(
    devices: &[String],
    cards: &'cards [CardMemory],
) -> Result<Vec<(&'cards CardMemory, GpuMemory)>, ServingError> {
    devices
        .iter()
        .map(|id| {
            cards
                .iter()
                .find(|card| &card.id == id)
                .and_then(|card| Some((card, card.memory?)))
                .ok_or_else(|| ServingError::GpuMemoryUnknown { device: id.clone() })
        })
        .collect()
}

/// Names the card that lacks the most. When every card passes, the smallest share holds the need on
/// each of them.
fn refuse_shortage(
    chosen: &[(&CardMemory, GpuMemory)],
    needed: u64,
    kept: KeptFree,
    room: impl Fn(&GpuMemory) -> u64,
) -> Result<(), ServingError> {
    let smallest = smallest_total(chosen.iter().map(|&(card, _)| card));
    let short = chosen
        .iter()
        .map(|&(card, memory)| {
            (
                required_free_keeping(needed, card, smallest, kept),
                card,
                memory,
            )
        })
        .filter(|(required, _, memory)| *required > room(memory))
        .max_by_key(|(required, _, memory)| required - room(memory));
    match short {
        None => Ok(()),
        Some((required, card, memory)) => Err(ServingError::GpuMemoryShortage {
            device: card.id.clone(),
            required,
            required_is_estimate: REQUIRED_IS_ESTIMATE,
            available: memory.available_bytes,
            total: memory.total_bytes,
        }),
    }
}

#[cfg(test)]
mod tests;
