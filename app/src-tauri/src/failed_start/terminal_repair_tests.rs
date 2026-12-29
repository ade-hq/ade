use super::{TerminalRenderer, TerminalRepairResult, terminal_view_repair_line};

#[test]
fn terminal_repair_log_contains_only_the_result_renderer_widths_and_time() {
    for (result, label) in [
        (TerminalRepairResult::Repaired, "repaired"),
        (TerminalRepairResult::NotRepaired, "not repaired"),
        (TerminalRepairResult::LateSize, "late size"),
    ] {
        let line = terminal_view_repair_line(result, TerminalRenderer::Webgl, 290, 64, 2500);
        assert_eq!(
            line,
            format!(
                "terminal view {label} (renderer=webgl old_cols=290 new_cols=64 elapsed_ms=2500)"
            )
        );
    }
}
