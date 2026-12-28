"""Run one exact case against each missing invariant."""
from pathlib import Path
import subprocess

gateway = Path("crates/ade-core/src/gateway")
listener = gateway / "listener.rs"
passes = gateway / "pass.rs"
current = "only_the_current_generation_can_use_its_pass"
taken = "a_taken_port_refuses_a_live_generation_and_moves_only_when_idle"
controls = [
    (listener, "Ok(Some(pass)) if passes.authenticate(pass).is_some()",
     "Ok(_) if { let _ = passes; true }", current, "a missing pass was accepted"),
    (passes, "passes.remove(&binding.terminal_id);", "let _ = &mut passes;", current,
     "a retired pass was accepted"),
    (passes, "if live != record.binding {", "if live.generation == 0 {",
     "same_installation_reattaches_only_the_original_live_binding",
     "a different live binding restored the pass"),
    (listener, "(Err(BindError::PortRecord | BindError::AddressInUse(_)), LiveGenerations::None)",
     "(Err(BindError::PortRecord | BindError::AddressInUse(_)), _)", taken,
     "a taken live port must be reported without moving the gateway"),
    (listener, "let existing = match saved {",
     "let claimed = saved.as_ref().ok().copied();\n        let existing = match saved {", taken,
     "the reported gateway port is occupied"),
]
for number, (path, old, mutant, test, expected) in enumerate(controls, 1):
    original = path.read_text()
    assert original.count(old) == 1, f"control {number}: source line changed"
    changed = original.replace(old, mutant, 1)
    if number == 5:
        actual = "let address = listener.local_addr().map_err(BindError::Socket)?;"
        assert changed.count(actual) == 1
        changed = changed.replace(
            actual, actual + "\n        let address = if live == LiveGenerations::None {"
            " claimed.map_or(address, |port| SocketAddr::from((LOOPBACK, port)))"
            " } else { address };", 1)
    try:
        path.write_text(changed)
        run = subprocess.run(
            ["cargo", "test", "--locked", "-p", "ade-core", "--test", "linked_key_gateway", test, "--", "--exact"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8",
            errors="replace", check=False)
    finally:
        path.write_text(original)
    print(f"CONTROL {number} {test}", flush=True)
    if (run.returncode == 0 or "running 1 test" not in run.stdout
            or "test result: FAILED. 0 passed; 1 failed;" not in run.stdout
            or expected not in run.stdout):
        # Control diagnostics may contain only the fixture's case output.
        print(run.stdout, end="")
        raise SystemExit(f"control {number} did not reach: {expected}")
    print(f"FAILED as expected: {expected}", flush=True)
