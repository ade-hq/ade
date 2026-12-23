//! What a company's managed settings say about the no-prompt mode, drop-in files included.

use std::fs;

use serde_json::json;

use super::{forbids_bypass, managed_settings_in};

#[test]
fn one_managed_file_that_forbids_the_mode_is_enough() {
    let forbid = json!({"permissions": {"disableBypassPermissionsMode": "disable"}}).to_string();
    let other = json!({"permissions": {"defaultMode": "plan"}, "disableAllHooks": true});
    let other = other.to_string();
    for (base, first, second, forbidden) in [
        (None, None, None, false),
        (Some(&other), Some(&other), Some(&other), false),
        (Some(&forbid), None, None, true),
        // A later file that says nothing about the mode takes nothing back.
        (Some(&forbid), Some(&other), None, true),
        (None, Some(&forbid), Some(&other), true),
        (Some(&other), None, Some(&forbid), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let drop_ins = dir.path().join("managed-settings.d");
        fs::create_dir(&drop_ins).unwrap();
        for (path, text) in [
            (dir.path().join("managed-settings.json"), base),
            (drop_ins.join("10-first.json"), first),
            (drop_ins.join("20-second.json"), second),
        ] {
            if let Some(text) = text {
                fs::write(path, text).unwrap();
            }
        }
        let settings = managed_settings_in(dir.path());
        assert_eq!(forbids_bypass(&settings), forbidden, "{settings}");
        // The hook switch beside it is still read.
        let hooks_off = [base, first, second].contains(&Some(&other));
        assert_eq!(settings["disableAllHooks"] == true, hooks_off, "{settings}");
    }
}
