use crate::wire::local_models::{FitProfile, MemoryFit};

const GIB: u64 = 1024 * 1024 * 1024;

pub(super) fn estimate(required: u64, available: Option<u64>) -> MemoryFit {
    let headroom = required.div_ceil(5).max(512 * 1024 * 1024);
    match available {
        None => MemoryFit::Unknown,
        Some(available) if available < required => MemoryFit::Insufficient,
        Some(available) if available - required < headroom => MemoryFit::Tight,
        Some(_) => MemoryFit::Fits,
    }
}

pub(super) fn reviewed(
    profiles: &[FitProfile],
    ram_available_bytes: Option<u64>,
    sorted_gpus: &[u64],
) -> MemoryFit {
    use MemoryFit::{Fits, Insufficient, Tight, Unknown};

    let mut best = Insufficient;
    for profile in profiles {
        let fit = match *profile {
            FitProfile::Gpu {
                cards, vram_gib, ..
            } => {
                if sorted_gpus.is_empty() {
                    Unknown
                } else {
                    let available = cards
                        .checked_sub(1)
                        .and_then(|index| sorted_gpus.get(usize::from(index)))
                        .copied()
                        .unwrap_or(0);
                    estimate(u64::from(vram_gib) * GIB, Some(available))
                }
            }
            FitProfile::Ram { ram_gib } | FitProfile::Server { ram_gib } => {
                estimate(u64::from(ram_gib) * GIB, ram_available_bytes)
            }
            // Ordinary host RAM doesn't establish that the machine has unified memory.
            FitProfile::Unified { .. } => Unknown,
        };
        match fit {
            Fits => return Fits,
            Tight => best = Tight,
            Unknown if best == Insufficient => best = Unknown,
            _ => {}
        }
    }
    if profiles.is_empty() { Unknown } else { best }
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
