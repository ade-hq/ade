import { readFileSync, writeFileSync } from "node:fs";

function replace(path, before, after) {
  const source = readFileSync(path, "utf8");
  if (source.split(before).length !== 2)
    throw new Error(`Expected one mutation site in ${path}: ${before}`);
  writeFileSync(path, source.replace(before, () => after));
}

const picker = "ui/src/core/BranchPicker.tsx";
const policy = "ui/src/overview/MergePolicy.tsx";
const strictness = "ui/src/overview/StrictnessCard.tsx";
switch (process.argv[2]) {
  case "reopen":
    replace(picker, "          else setReading(result);", "          setReading(result);");
    break;
  case "stale-search":
    replace(picker, "requested === searchSeq && search === searchText()", "requested <= searchSeq");
    replace(picker, "if (search) setSearched({ search, result });", "if (search) setSearched({ search: searchText(), result });");
    break;
  case "gone-after-search":
    replace(picker, "    const row = reading()?.branches.find(", "    const row = (searched()?.result ?? reading())?.branches.find(");
    break;
  case "read-event":
    replace(picker, "          revision = Math.max(revision, event.data.revision);\n          void receive();",
      "          revision = Math.max(revision, event.data.revision);");
    break;
  case "refresh-focus":
    replace(picker, '        if (target.closest(".branch-picker-tools button"))\n          event.preventDefault();',
      '        if (target.closest(".branch-picker-tools button")) return;');
    break;
  case "warning-pin":
    replace(picker, "warnings().slice(0, 2)", "warnings().slice(0, 0)");
    break;
  case "suffix":
    replace("ui/src/core/BranchLabel.tsx", "    const measure = () =>\n        setDisplay(visibleLabel(name, element, place === \"row\"));",
      '    const measure = () => setDisplay(name);');
    break;
  case "popup-bounds":
    replace("ui/src/core/branch-picker.css", "  .branch-picker .dropdown-popup {",
      "  .merge-policy .branch-picker .dropdown-popup {");
    break;
  case "strictness-reset":
    replace(strictness, "  const [added, setAdded] = createSignal<string>();",
      "  const [added, setAdded] = createSignal<string>();\n  const [picked, setPicked] = createSignal<import(\"../core/BranchPicker\").BranchChoice>();");
    replace(strictness, "                  onPick={(branch) => addBranch(branch.name)}",
      "                  value={picked()}\n                  onPick={(branch) => { setPicked(branch); addBranch(branch.name); }}");
    break;
  case "worktree-ref":
    replace("ui/src/core/WorktreePanel.tsx", "setSelected({ ...choice, ref });", "setSelected({ ...choice, ref: choice.name });");
    break;
  case "strictness-name":
    replace(strictness, "                  onPick={(branch) => addBranch(branch.name)}",
      "                  onPick={(branch, ref) => addBranch(ref)}");
    break;
  case "require-pushed":
    replace(policy, "local={!current().requiresPushedHandin}", "local");
    break;
  case "save-local":
    replace(policy, 'save("target", { target: name, targetRemote: remote })', 'save("target", { target: name, targetRemote: remote ?? "origin" })');
    break;
  default:
    throw new Error("Name a probe mutation");
}
