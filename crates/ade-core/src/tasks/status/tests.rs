use super::{Coalescer, coalescer::COALESCE_MS};

#[test]
fn a_single_change_leaves_nothing_deferred() {
    let coalescer = Coalescer::default();
    assert!(coalescer.observe("task", 5_000));
    assert!(coalescer.flush(5_000 + COALESCE_MS).is_empty());
    assert!(coalescer.flush(5_000 + 2 * COALESCE_MS).is_empty());
}
