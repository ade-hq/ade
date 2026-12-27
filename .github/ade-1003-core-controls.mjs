import assert from "node:assert/strict";
import fs from "node:fs";

const lifecycle = "crates/ade-core/src/pty/lifecycle";
const file = `${lifecycle}/agent_tab.rs`;
const update = (path, before, after) => {
  const source = fs.readFileSync(path, "utf8");
  assert.equal(source.split(before).length, 2, `expected one match in ${path}`);
  fs.writeFileSync(path, source.replace(before, after));
};

update(
  file,
  "        let launch = self\n",
  "        let mut launch = self\n",
);
update(
  file,
  "        spec.program = launch.program;",
  `        // Restore the old terminal-only behavior for the negative controls.
        match self.requested.client {
            AccountClient::ClaudeCode => spec.env.set("ANTHROPIC_API_KEY", "fixture-placeholder"),
            AccountClient::Codex => spec.env.set("CODEX_API_KEY", "fixture-placeholder"),
            AccountClient::QwenCode => launch.args.clear(),
            AccountClient::Antigravity => spec.env.set("GOOGLE_APPLICATION_CREDENTIALS", "fixture-placeholder"),
            AccountClient::OpenCode2 => {}
        }
        spec.program = launch.program;`,
);
update(file, "        if self.requested.terms.as_ref() != Some(&terms) {", "        if false {");
update(file, "        accounts::gate::refuse_held(&store, &requested.account_id)?;\n", "");
update(`${lifecycle}/account_start.rs`, "    gate::refuse_held(store, account_id)?;\n", "");
update(
  "crates/ade-core/src/agents/opencode.rs",
  `    let content = env
        .get(OsStr::new(CONTENT))
        .filter(|text| text.to_str().is_none_or(|text| !text.trim().is_empty()));`,
  "    let content = env.get(OsStr::new(CONTENT));",
);
