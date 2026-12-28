import { readFileSync, writeFileSync } from "node:fs";

function replaceOnce(file, before, after) {
  const source = readFileSync(file, "utf8");
  if (source.split(before).length !== 2) {
    throw new Error("The control did not find exactly one site in " + file);
  }
  writeFileSync(file, source.replace(before, after));
}

switch (process.argv[2]) {
  case "head":
    break;
  case "without-reply":
    replaceOnce(
      "crates/ade-core/src/ipc/control/grants.rs",
      "let direct_reply = mail::is_direct_reply(caller, args);",
      "let direct_reply = std::hint::black_box(false) && mail::is_direct_reply(caller, args);",
    );
    break;
  case "without-clock-rules":
    replaceOnce(
      "crates/ade-core/src/tasks/clock_claims.rs",
      "|| sentence_schedule(original, &words, &ends, anchor, time);",
      "|| (std::hint::black_box(false) && sentence_schedule(original, &words, &ends, anchor, time));",
    );
    break;
  default:
    throw new Error("Unknown team mail arm");
}
