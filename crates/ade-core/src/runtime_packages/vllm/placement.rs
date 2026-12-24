//! Checks a requested vLLM placement before a launch and turns it into the tensor-parallel size
//! and the device mask (local-engines.md 2.3). The checks take the host's device list and the
//! model's shape as values, so hosted CI proves each refusal on fixtures without a GPU.
//!
//! The `gpu_verification` refusal of a row that is not `verified` comes before these checks in
//! the `engine` action (local-engines.md, rules); nothing here starts a process.

use std::collections::HashSet;
use std::num::NonZeroU8;

use serde::Deserialize;
use serde_json::Value;

use crate::runtime_packages::serving::ServingError;
use crate::wire::local_models::{Device, EngineBackend, Placement, PlacementRefusal};

/// The largest placement a request can name (local-engines.md 2.3).
pub const MAX_RANKS: u8 = 16;

/// The number of ranks of one vLLM launch, `--tensor-parallel-size`. Always 1 to `MAX_RANKS`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TensorParallel(NonZeroU8);

impl TensorParallel {
    pub const ONE: Self = Self(NonZeroU8::MIN);

    pub fn new(ranks: u8) -> Option<Self> {
        NonZeroU8::new(ranks)
            .filter(|ranks| ranks.get() <= MAX_RANKS)
            .map(Self)
    }

    pub fn ranks(self) -> u8 {
        self.0.get()
    }
}

/// Whether a backend's build has a tensor-parallel setting (ADE-20: the typed tensor-parallel
/// capability). Without one, a placement holds one card at most.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TensorParallelCapability {
    Unsupported,
    Ranks,
}

impl TensorParallelCapability {
    /// The ROCm build splits a model across cards (vLLM parallelism, local-engines.md 10). The
    /// Metal profile is card 21-B and states its own capability there; until then no other
    /// backend has one.
    pub fn of(backend: EngineBackend) -> Self {
        match backend {
            EngineBackend::Rocm => Self::Ranks,
            _ => Self::Unsupported,
        }
    }
}

/// The attention shape that decides how many ranks a model splits into. vLLM reads it from the
/// text part of the model's `config.json`, `text_config` when the model has one.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub struct ModelShape {
    #[serde(rename = "num_attention_heads")]
    pub attention_heads: u32,
    /// Models without grouped-query attention omit it and have one key-value head per head.
    #[serde(rename = "num_key_value_heads")]
    pub key_value_heads: Option<u32>,
}

impl ModelShape {
    /// Reads the shape from a pinned `config.json`. Errors: `InvalidSettings` when the file is not
    /// JSON or names no attention heads.
    pub fn from_config(config: &[u8]) -> Result<Self, ServingError> {
        ModelShape::deserialize(text_config(config)?)
            .ok()
            .filter(|shape| shape.attention_heads > 0 && shape.key_value_heads != Some(0))
            .ok_or(ServingError::InvalidSettings)
    }

    /// vLLM divides the attention heads evenly across ranks, and either divides the key-value
    /// heads or copies each of them to a whole number of ranks (vLLM parallelism,
    /// local-engines.md 10).
    pub fn splits_into(self, ranks: TensorParallel) -> bool {
        let ranks = u32::from(ranks.ranks());
        let key_value_heads = self.key_value_heads.unwrap_or(self.attention_heads);
        self.attention_heads.is_multiple_of(ranks)
            && (key_value_heads.is_multiple_of(ranks) || ranks.is_multiple_of(key_value_heads))
    }
}

/// The text part of a `config.json`: `text_config` when the model has one. Errors:
/// `InvalidSettings` when the file is not JSON.
pub(super) fn text_config(config: &[u8]) -> Result<Value, ServingError> {
    let mut config: Value =
        serde_json::from_slice(config).map_err(|_| ServingError::InvalidSettings)?;
    Ok(match config.get_mut("text_config") {
        Some(text) if text.is_object() => text.take(),
        _ => config,
    })
}

/// Which cards one launch sees, in rank order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceMask {
    /// The CPU path: no card is visible.
    Cpu,
    /// The runtime ordinals of the chosen cards, rank 0 first.
    Cards(Vec<u8>),
}

/// A placement that passed every check of local-engines.md 2.3.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedPlacement {
    pub tensor_parallel: TensorParallel,
    pub mask: DeviceMask,
}

/// The row that a placement asks to run on.
#[derive(Clone, Copy, Debug)]
pub struct PlacementRow {
    pub backend: EngineBackend,
    pub cpu_fallback: bool,
}

/// Checks a requested placement against the host's cards and the model, in the order of the
/// table in local-engines.md 2.3, and returns the first refusal.
///
/// A card's ordinal is its position among the host's cards that list the row's backend, in the
/// order the platform reports them (2.2). My inference: the runtime numbers its visible cards
/// in that order.
pub fn check_placement(
    requested: &Placement,
    row: PlacementRow,
    host: &[Device],
    model: ModelShape,
) -> Result<CheckedPlacement, PlacementRefusal> {
    let capability = TensorParallelCapability::of(row.backend);
    let mut mask = Vec::with_capacity(requested.devices.len());
    for id in &requested.devices {
        let device = host
            .iter()
            .find(|device| &device.id == id)
            .ok_or(PlacementRefusal::UnknownDevice)?;
        if !device.backends.contains(&row.backend) {
            return Err(PlacementRefusal::BackendUnsupported);
        }
        let ordinal = host
            .iter()
            .filter(|device| device.backends.contains(&row.backend))
            .position(|device| &device.id == id)
            .and_then(|ordinal| u8::try_from(ordinal).ok())
            .ok_or(PlacementRefusal::UnknownDevice)?;
        mask.push(ordinal);
    }
    if mask.len() > 1 && capability == TensorParallelCapability::Unsupported {
        return Err(PlacementRefusal::TensorParallelUnsupported);
    }
    let tensor_parallel = if mask.is_empty() {
        if !row.cpu_fallback {
            return Err(PlacementRefusal::NoCpuPath);
        }
        match requested.tensor_parallel {
            Some(ranks) => TensorParallel::new(ranks).ok_or(PlacementRefusal::DeviceCount)?,
            None => TensorParallel::ONE,
        }
    } else {
        // A request names each card once. A repeated card is one rank short of its count.
        let distinct = mask.iter().collect::<HashSet<_>>().len();
        let ranks = match capability {
            TensorParallelCapability::Ranks => requested.tensor_parallel,
            TensorParallelCapability::Unsupported => Some(1),
        };
        ranks
            .filter(|&ranks| usize::from(ranks) == mask.len() && distinct == mask.len())
            .and_then(TensorParallel::new)
            .ok_or(PlacementRefusal::DeviceCount)?
    };
    if !model.splits_into(tensor_parallel) {
        return Err(PlacementRefusal::Shards);
    }
    Ok(CheckedPlacement {
        tensor_parallel,
        mask: if mask.is_empty() {
            DeviceMask::Cpu
        } else {
            DeviceMask::Cards(mask)
        },
    })
}

#[cfg(test)]
mod tests;
