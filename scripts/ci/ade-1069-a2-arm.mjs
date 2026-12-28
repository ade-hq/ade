import { readFileSync, writeFileSync } from "node:fs";

const handovers = "crates/ade-core/src/pty/lifecycle/handovers.rs";
const recovery = "crates/ade-core/src/pty/lifecycle/roles/recovery.rs";

function replace(file, before, after) {
  const source = readFileSync(file, "utf8");
  if (source.split(before).length !== 2) {
    throw Error(`Expected one control site in ${file}`);
  }
  writeFileSync(file, source.replace(before, after));
}

const mode = process.argv[2];
switch (mode) {
  case "native":
  case "loopback":
    break;
  case "without-first":
    replace(
      handovers,
      "self.session.stops() != self.stops",
      "self.session.stops() < self.stops",
    );
    break;
  case "without-claude-pin":
  case "without-codex-pin":
    replace(
      handovers,
      "            } else {\n" +
        "                // Antigravity pins before these locks because its proof can ask the program.\n" +
        "                // The other programs' pins read local settings and set up the plan we spawn.\n" +
        "                pick.pin(self.service, &account, &mut launch.plan)?;\n" +
        "            }",
      "            }",
    );
    break;
  case "launcher-is-limits":
    replace(
      handovers,
      "limits_read: limits_account == Some(account),",
      "limits_read: limits_account.is_none() || limits_account == Some(account),",
    );
    break;
  case "waits-before-fallback":
    replace(
      recovery,
      "silent_program.get_or_insert(client);\n                continue;",
      "return Ok(Some(wait_for_handover_program(client)));",
    );
    replace(recovery, "        let mut silent_program = None;\n", "");
    replace(
      recovery,
      "                    if let Some(client) = silent_program {\n" +
        "                        return Ok(Some(wait_for_handover_program(client)));\n" +
        "                    }\n",
      "",
    );
    break;
  default:
    throw Error(`Unknown handover proof arm ${mode}`);
}
