"""Temporary prints for the two failures of the dead-server case. Never merged."""
import pathlib
import sys

product = pathlib.Path(sys.argv[1])
LOG = "/tmp/ade791-events.log"


def edit(path, old, new):
    file = product / path
    text = file.read_text(encoding="utf-8")
    assert text.count(old) == 1, (path, old, text.count(old))
    file.write_text(text.replace(old, new), encoding="utf-8")


monitor = "crates/ade-core/src/agents/opencode/monitor.rs"
edit(
    monitor,
    "    let data = &event[\"data\"];\n    // OpenCode names no location",
    "    let data = &event[\"data\"];\n"
    "    diag(format!(\n"
    "        \"ev {:p} launch={launch} boundary={boundary} {} created={} sid={} location={} error={}\",\n"
    "        snapshot, event[\"type\"], event[\"created\"], data[\"sessionID\"],\n"
    "        event.get(\"location\").is_some(), data[\"error\"]\n"
    "    ));\n"
    "    // OpenCode names no location",
)
edit(
    monitor,
    "        if let Some(reason) = snapshot.local_failure {\n            generation.binding.last_error = Some(reason.into());",
    "        if let Some(reason) = snapshot.local_failure {\n"
    "            diag(format!(\"apply {reason} unreached={:?}\", snapshot.unreached));\n"
    "            generation.binding.last_error = Some(reason.into());",
)
edit(
    monitor,
    "        let mut snapshot = snapshot.lock().expect(\"OpenCode reports poisoned\");\n        snapshot.unsent = true;",
    "        let mut snapshot = snapshot.lock().expect(\"OpenCode reports poisoned\");\n"
    "        diag(\"the first message was not taken\".into());\n"
    "        snapshot.unsent = true;",
)
file = product / monitor
file.write_text(
    file.read_text(encoding="utf-8")
    + "\nfn diag(line: String) {\n"
    "    use std::io::Write;\n"
    f"    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(\"{LOG}\") {{\n"
    "        let _ = writeln!(file, \"{} {line}\", now());\n"
    "    }\n"
    "}\n",
    encoding="utf-8",
)

plugin = "crates/ade-core/src/agents/opencode/tool-environment.mjs"
edit(
    plugin,
    'import { connect } from "node:net";\n',
    'import { connect } from "node:net";\nimport { appendFileSync } from "node:fs";\n'
    f'const diag = (line) => appendFileSync("{LOG}", `${{Date.now()}} hook ${{line}}\\n`);\n',
)
edit(
    plugin,
    "      if (event.model.providerID !== PROVIDER) return;\n",
    "      diag(`session=${event.sessionID} attempt=${event.attempt} retry=${event.decision?.retry} error=${JSON.stringify(event.error)}`);\n"
    "      if (event.model.providerID !== PROVIDER) return;\n",
)
edit(
    plugin,
    "    } catch {\n      // The client retries",
    "    } catch (cause) {\n      diag(`threw ${cause}`);\n      // The client retries",
)

case = "crates/ade-core/tests/opencode_real.rs"
edit(
    case,
    "        bench.types(project, \"\\r\");\n        bench.until_within(\n            SILENT_SERVER_SAID,",
    "        thread::sleep(Duration::from_secs(3));\n"
    "        let picture = bench.picture();\n"
    "        eprintln!(\"DIAG typed {message}, before Enter\\n{picture}\\nDIAG end\");\n"
    "        bench.types(project, \"\\r\");\n"
    "        thread::sleep(Duration::from_secs(3));\n"
    "        let picture = bench.picture();\n"
    "        eprintln!(\"DIAG after Enter of {message}\\n{picture}\\nDIAG end\");\n"
    "        bench.until_within(\n            SILENT_SERVER_SAID,",
)
