import { readFileSync, writeFileSync } from "node:fs";

const path = "crates/ade-core/src/pty/lifecycle/roles.rs";
const original = readFileSync(path, "utf8");
const acquire =
  '        let request = self.start_request_order(receipt);\n' +
  '        let _request = request.lock().expect("start request poisoned");\n';
const definition = /^    fn start_request_order\([^\n]*\n.*?^    \}\n\n/ms;
if (original.split(acquire).length !== 3 || !definition.test(original)) {
  throw new Error("Expected the receipt order helper and its start and relaunch callers");
}
writeFileSync(path, original.replaceAll(acquire, "").replace(definition, ""));
