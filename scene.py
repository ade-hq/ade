# Takes the mended scene of the Codex try from ADE-835 (40e03ed4).
import os
here = os.path.dirname(os.path.abspath(__file__))
p = "crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset.rs"
s = open(p, encoding="utf-8", newline="").read()
i = s.index("fn the_last_try_told_its_session"); j = s.index("\n}\n", i) + 3
open(p, "w", encoding="utf-8", newline="").write(s[:i] + open(os.path.join(here, "scene.rs"), encoding="utf-8", newline="").read() + s[j:])
