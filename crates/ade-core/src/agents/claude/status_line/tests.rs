use serde_json::json;

use super::*;

const SPACED: &str = r"C:\Program Files\ade\ade-core.exe";
const PLAIN: &str = r"C:\Users\runner\AppData\Local\ade\ade-core.exe";
const TAIL_TEXT: &str = "--ade-hook claude_statusline";

fn command(text: &str, way: Way) -> StatusLine {
    StatusLine::Command {
        command: format!("{text} {TAIL_TEXT}"),
        way,
    }
}

fn bare() -> Facts {
    Facts {
        bare_name: Some("ade-hook.exe".into()),
        short_path: None,
    }
}

#[test]
fn linux_and_macos_keep_the_quoted_path() {
    for os in [HostOs::Linux, HostOs::Macos] {
        // Whatever the facts say: they are Windows facts.
        for facts in [Facts::default(), bare()] {
            assert_eq!(
                status_line(os, "/opt/ade/ade-core", &facts),
                command("'/opt/ade/ade-core'", Way::Quoted)
            );
            assert_eq!(
                status_line(os, "/home/user/o'neil/ade core/ade-core", &facts),
                command("'/home/user/o'\\''neil/ade core/ade-core'", Way::Quoted)
            );
        }
        assert_eq!(
            first_choice(os, "/opt/ade/ade-core"),
            format!("'/opt/ade/ade-core' {TAIL_TEXT}")
        );
    }
}

#[test]
fn windows_takes_the_bare_name_first_even_for_a_path_with_a_space() {
    assert_eq!(
        status_line(HostOs::Windows, SPACED, &bare()),
        command("ade-hook.exe", Way::BareName)
    );
    assert_eq!(
        status_line(HostOs::Windows, PLAIN, &bare()),
        command("ade-hook.exe", Way::BareName)
    );
    assert_eq!(
        first_choice(HostOs::Windows, SPACED),
        format!("ade-hook.exe {TAIL_TEXT}")
    );
}

#[test]
fn without_the_bare_name_a_plain_path_goes_in_with_forward_slashes_and_no_quotes() {
    assert_eq!(
        status_line(HostOs::Windows, PLAIN, &Facts::default()),
        command(
            "C:/Users/runner/AppData/Local/ade/ade-core.exe",
            Way::ForwardSlashes
        )
    );
}

#[test]
fn a_path_with_a_space_takes_the_short_path_when_the_volume_has_one() {
    let facts = Facts {
        bare_name: None,
        short_path: Some(r"C:\PROGRA~1\ade\ade-core.exe".into()),
    };
    assert_eq!(
        status_line(HostOs::Windows, SPACED, &facts),
        command(
            "C:/PROGRA~1/ade/ade-core.exe",
            Way::ShortPath
        )
    );
}

#[test]
fn the_owner_keeps_the_status_line_only_when_no_name_works() {
    // No short names on the volume: the call returns the long path, which has the space.
    let unchanged = Facts {
        bare_name: None,
        short_path: Some(SPACED.into()),
    };
    for facts in [Facts::default(), unchanged] {
        assert_eq!(
            status_line(HostOs::Windows, SPACED, &facts),
            StatusLine::OwnerKept
        );
    }
}

#[test]
fn a_path_a_shell_reads_is_not_plain() {
    for path in [
        r"C:\Users\a&b\ade-core.exe",
        r"C:\Users\a(1)\ade-core.exe",
        r"C:\Users\a$b\ade-core.exe",
        r"C:\Users\a%b%\ade-core.exe",
        r"C:\Users\a'b\ade-core.exe",
        r"C:\Users\Ада\ade-core.exe",
        "",
    ] {
        assert!(!plain(&forward(path)), "{path}");
        assert_eq!(
            status_line(HostOs::Windows, path, &Facts::default()),
            StatusLine::OwnerKept,
            "{path}"
        );
    }
    assert!(plain("C:/Users/runner~1/ade-core.exe"));
    assert!(plain("//server/share/ade-core.exe"));
}

#[test]
fn a_bare_name_that_is_not_plain_is_not_used() {
    let facts = Facts {
        bare_name: Some("ade hook.exe".into()),
        short_path: None,
    };
    assert_eq!(
        status_line(HostOs::Windows, PLAIN, &facts),
        command(
            "C:/Users/runner/AppData/Local/ade/ade-core.exe",
            Way::ForwardSlashes
        )
    );
}

#[test]
fn the_choice_keeps_the_owners_padding_and_refresh_interval() {
    let mut settings = json!({
        "hooks": {},
        "statusLine": {"type": "command", "command": "provisional", "padding": 2, "refreshInterval": 7},
    });
    apply(
        &mut settings,
        command("C:/a/ade-core.exe", Way::ForwardSlashes),
    );
    assert_eq!(
        settings["statusLine"],
        json!({
            "type": "command",
            "command": format!("C:/a/ade-core.exe {TAIL_TEXT}"),
            "padding": 2,
            "refreshInterval": 7,
        })
    );
}

#[test]
fn keeping_the_owners_line_leaves_no_status_line_and_every_hook() {
    let mut settings = json!({
        "hooks": {"Stop": [{"hooks": []}]},
        "statusLine": {"type": "command", "command": "provisional", "padding": 2},
    });
    apply(&mut settings, StatusLine::OwnerKept);
    assert_eq!(settings, json!({"hooks": {"Stop": [{"hooks": []}]}}));
}

#[test]
fn a_choice_never_adds_a_status_line_that_was_not_written() {
    let mut settings = json!({"hooks": {}});
    apply(&mut settings, command("ade-hook.exe", Way::BareName));
    assert_eq!(settings, json!({"hooks": {}}));
}

#[test]
fn every_choice_has_its_own_trace_stage() {
    let stages = [
        command("x", Way::Quoted).stage(),
        command("x", Way::BareName).stage(),
        command("x", Way::ForwardSlashes).stage(),
        command("x", Way::ShortPath).stage(),
        StatusLine::OwnerKept.stage(),
    ];
    let mut unique = stages.to_vec();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), stages.len());
}

#[test]
fn the_hook_launcher_is_made_once_and_named_for_the_host() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let core = scratch.path().join("ade-core-binary");
    fs::write(&core, b"core").unwrap();
    let name = ensure_hook_launcher(&data, &core).unwrap();
    assert_eq!(name, ade_memory::launcher::exe_file_name(HOOK_LAUNCHER));
    let launcher = data.join("bin").join(&name);
    assert!(launcher.is_file());
    assert_eq!(fs::read(&launcher).unwrap(), b"core");
    // A second launch finds it current and leaves it.
    assert!(same_program(&launcher, &core));
    assert_eq!(ensure_hook_launcher(&data, &core).unwrap(), name);
}

#[test]
fn a_launcher_of_an_older_core_is_replaced() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    let old = scratch.path().join("old-core");
    let new = scratch.path().join("new-core");
    fs::write(&old, b"old").unwrap();
    fs::write(&new, b"newer core").unwrap();
    let name = ensure_hook_launcher(&data, &old).unwrap();
    let launcher = data.join("bin").join(&name);
    assert!(!same_program(&launcher, &new));
    ensure_hook_launcher(&data, &new).unwrap();
    assert_eq!(fs::read(&launcher).unwrap(), b"newer core");
}
