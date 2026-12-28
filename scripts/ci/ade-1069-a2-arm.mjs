import { readFileSync, writeFileSync } from "node:fs";

const handovers = "crates/ade-core/src/pty/lifecycle/handovers.rs";
const lifecycle = "crates/ade-core/src/pty/lifecycle.rs";
const launcher = "crates/ade-core/src/agents/claude/launch.rs";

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
  case "without-version":
    replace(
      launcher,
      "        proof.version.clone_from(&version);",
      "        proof.version = None;",
    );
    break;
  case "without-claude-handover-billing-check":
    replace(
      lifecycle,
      "                    pick.check_billing(service, &account, &spec, previous)?;",
      "                    if handover.is_none()\n" +
        "                        || account.account.client != crate::wire::agents::AccountClient::ClaudeCode\n" +
        "                    {\n" +
        "                        pick.check_billing(service, &account, &spec, previous)?;\n" +
        "                    }",
    );
    break;
  case "without-codex-pin":
    replace(
      handovers,
      "            } else if account.account.client != AccountClient::ClaudeCode {",
      "            } else if !matches!(account.account.client, AccountClient::ClaudeCode | AccountClient::Codex) {",
    );
    break;
  case "launcher-is-limits":
    replace(
      handovers,
      "limits_read: limits_account == Some(account),",
      "limits_read: limits_account.is_none() || limits_account == Some(account),",
    );
    break;
  default:
    throw Error(`Unknown handover proof arm ${mode}`);
}
