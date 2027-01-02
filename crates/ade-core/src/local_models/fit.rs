use ade_platform::CardMemory;

use crate::{
    runtime_packages::vllm::memory::{
        KeptFree, ModelMemory, required_free_keeping, smallest_total,
    },
    wire::local_models::{FitProfile, GpuMemory, MemoryFit, ReviewedFit},
};

const GIB: u64 = 1024 * 1024 * 1024;
const VRAM_DRIVER_RESERVE: u64 = 64 * 1024 * 1024;

pub(super) fn estimate(required: u64, available: Option<u64>) -> MemoryFit {
    match available {
        None => MemoryFit::Unknown,
        Some(available) if available < required => MemoryFit::Insufficient,
        Some(available) if available - required < headroom(required) => MemoryFit::Tight,
        Some(_) => MemoryFit::Fits,
    }
}

fn headroom(required: u64) -> u64 {
    required.div_ceil(5).max(512 * 1024 * 1024)
}

/// `reviewed_keeping` with the defaults of local-engines.md 11.4.
#[cfg(test)]
pub(super) fn reviewed(
    profiles: &[FitProfile],
    ram_available_bytes: Option<u64>,
    sorted_gpus: &[GpuMemory],
    vllm: Option<(ModelMemory, &[CardMemory])>,
) -> ReviewedFit {
    reviewed_keeping(
        profiles,
        ram_available_bytes,
        sorted_gpus,
        vllm,
        KeptFree::default(),
    )
}

/// `vllm` is what a model that vLLM serves needs, with the cards it could start on. `kept` is what
/// a vLLM start keeps free on them, so the page promises no start that core refuses
/// (local-engines.md 11.4).
pub(super) fn reviewed_keeping(
    profiles: &[FitProfile],
    ram_available_bytes: Option<u64>,
    sorted_gpus: &[GpuMemory],
    vllm: Option<(ModelMemory, &[CardMemory])>,
    kept: KeptFree,
) -> ReviewedFit {
    let placements: Vec<_> = profiles
        .iter()
        .map(|profile| match *profile {
            FitProfile::Gpu {
                cards, vram_gib, ..
            } => match vllm {
                Some((model, host)) => vllm_fit(model, cards, host, kept),
                None => gpu_fit(cards, vram_gib, sorted_gpus),
            },
            FitProfile::Ram { ram_gib } | FitProfile::Server { ram_gib } => {
                estimate_class(ram_gib, ram_available_bytes)
            }
            // Ordinary host RAM doesn't establish that the machine has unified memory.
            FitProfile::Unified { .. } => MemoryFit::Unknown,
        })
        .collect();
    let fit = placements
        .iter()
        .copied()
        .max_by_key(rank)
        .unwrap_or(MemoryFit::Unknown);
    ReviewedFit { fit, placements }
}

fn rank(fit: &MemoryFit) -> u8 {
    match fit {
        MemoryFit::Insufficient => 0,
        MemoryFit::Unknown => 1,
        MemoryFit::Tight => 2,
        MemoryFit::Fits => 3,
    }
}

/// The estimate for the `cards` best cards of the host, from the need and the free memory that a
/// vLLM start checks, so the page promises no start that core refuses (local-engines.md 5.1).
fn vllm_fit(model: ModelMemory, cards: u8, host: &[CardMemory], kept: KeptFree) -> MemoryFit {
    if host.is_empty() {
        return MemoryFit::Unknown;
    }
    let needed = model.needed_per_card(cards);
    let fit = |card: &CardMemory, smallest| {
        let available = card.memory.map(|memory| memory.available_bytes);
        estimate(
            required_free_keeping(needed, card, smallest, kept),
            available,
        )
    };
    let mut best: Vec<_> = host.iter().collect();
    best.sort_by_key(|card| std::cmp::Reverse(rank(&fit(card, smallest_total([*card])))));
    let Some(group) = best.get(..usize::from(cards)) else {
        return MemoryFit::Insufficient;
    };
    let smallest = smallest_total(group.iter().copied());
    group
        .iter()
        .map(|card| fit(card, smallest))
        .min_by_key(rank)
        .unwrap_or(MemoryFit::Insufficient)
}

fn gpu_fit(cards: u8, vram_gib: u16, sorted_gpus: &[GpuMemory]) -> MemoryFit {
    if sorted_gpus.is_empty() {
        return MemoryFit::Unknown;
    }
    let class_bytes = u64::from(vram_gib) * GIB;
    // Reported total VRAM can exclude both ECC parity (1/16) and driver reservations.
    let minimum_total = class_bytes.saturating_sub(class_bytes / 16 + VRAM_DRIVER_RESERVE);
    let card = cards.checked_sub(1).and_then(|index| {
        sorted_gpus
            .iter()
            .filter(|gpu| gpu.total_bytes >= minimum_total)
            .nth(usize::from(index))
    });
    match card {
        Some(gpu) => estimate_class(vram_gib, Some(gpu.available_bytes)),
        None => MemoryFit::Insufficient,
    }
}

fn estimate_class(gib: u16, available: Option<u64>) -> MemoryFit {
    // The reviewed capacity class already includes working headroom.
    let class_bytes = u64::from(gib) * GIB;
    estimate(class_bytes.saturating_sub(headroom(class_bytes)), available)
}

#[cfg(test)]
#[test]
fn distinguishes_short_tight_and_comfortable_memory() {
    const MIB: u64 = 1024 * 1024;
    let small = 1024 * MIB;
    let large = 4096 * MIB;
    assert_eq!(estimate(small, None), MemoryFit::Unknown);
    assert_eq!(estimate(small, Some(small - 1)), MemoryFit::Insufficient);
    assert_eq!(estimate(small, Some(small)), MemoryFit::Tight);
    assert_eq!(
        estimate(small, Some(small + 512 * MIB - 1)),
        MemoryFit::Tight
    );
    assert_eq!(estimate(small, Some(small + 512 * MIB)), MemoryFit::Fits);
    assert_eq!(
        estimate(large, Some(large + large.div_ceil(5) - 1)),
        MemoryFit::Tight
    );
    assert_eq!(
        estimate(large, Some(large + large.div_ceil(5))),
        MemoryFit::Fits
    );
}
