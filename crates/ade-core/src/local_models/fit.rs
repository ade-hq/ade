use crate::wire::local_models::MemoryFit;

pub(super) fn estimate(required: u64, available: Option<u64>) -> MemoryFit {
    let headroom = required.div_ceil(5).max(512 * 1024 * 1024);
    match available {
        None => MemoryFit::Unknown,
        Some(available) if available < required => MemoryFit::Insufficient,
        Some(available) if available - required < headroom => MemoryFit::Tight,
        Some(_) => MemoryFit::Fits,
    }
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
