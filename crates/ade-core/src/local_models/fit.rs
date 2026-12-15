#[cfg(test)]
fn estimate(required: u64, available: Option<u64>) -> &'static str {
    match available {
        None => "unknown",
        Some(available) if available < required => "insufficient",
        Some(_) => "fits",
    }
}

#[cfg(test)]
#[test]
fn distinguishes_short_tight_and_comfortable_memory() {
    const MIB: u64 = 1024 * 1024;
    let small = 1024 * MIB;
    let large = 4096 * MIB;
    assert_eq!(estimate(small, None), "unknown");
    assert_eq!(estimate(small, Some(small - 1)), "insufficient");
    assert_eq!(estimate(small, Some(small)), "tight");
    assert_eq!(estimate(small, Some(small + 512 * MIB - 1)), "tight");
    assert_eq!(estimate(small, Some(small + 512 * MIB)), "fits");
    assert_eq!(
        estimate(large, Some(large + large.div_ceil(5) - 1)),
        "tight"
    );
    assert_eq!(estimate(large, Some(large + large.div_ceil(5))), "fits");
}
