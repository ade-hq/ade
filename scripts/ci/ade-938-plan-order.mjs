import { readFileSync } from "node:fs";
import { join } from "node:path";

const scenarios = {
  old: 100,
  new: 40,
  "old-late": 1,
  "new-late": 1,
  "new-double": 1,
};
const directory = process.argv[2];
const results = new Map();
for (const [scenario, count] of Object.entries(scenarios)) {
  const log = readFileSync(join(directory, scenario + ".log"), "utf8");
  const rounds = log.split("\n").flatMap((line) => {
    const marker = line.indexOf("ADE-938-plan {");
    return marker === -1
      ? []
      : [JSON.parse(line.slice(marker + "ADE-938-plan ".length))];
  });
  results.set(scenario, { log, rounds });
  const passed = rounds.filter((round) => round.passed).length;
  console.log(
    scenario +
      ": " +
      passed +
      " passed, " +
      (rounds.length - passed) +
      " failed, " +
      count +
      " scheduled",
  );
  if (rounds.length !== count) process.exitCode = 1;
}

function show(round, label) {
  if (!round) {
    console.log(label + ": no round");
    return;
  }
  console.log(label + " #" + round.repeat + (round.passed ? " pass" : " fail"));
  for (const { at, event, tab, reader, why, ...rest } of round.events) {
    console.log(
      at +
        "ms " +
        event +
        " " +
        [tab, reader, why].filter(Boolean).join(" | ") +
        " " +
        JSON.stringify(rest),
    );
  }
}

const old = results.get("old").rounds;
const fixed = results.get("new").rounds;
show(
  old.find((round) => round.passed),
  "Natural old green",
);
show(
  old.find((round) => !round.passed),
  "Natural old red",
);
show(fixed.find((round) => !round.passed) ?? fixed[0], "Paused form");
for (const scenario of ["old-late", "new-late", "new-double"]) {
  show(results.get(scenario).rounds[0], scenario);
}

const lateOld = results.get("old-late");
const lateNew = results.get("new-late");
const doubleNew = results.get("new-double");
if (
  lateOld.rounds[0]?.passed !== false ||
  !lateOld.log.includes("Error: Overview reads the plan once") ||
  lateNew.rounds[0]?.passed !== true ||
  doubleNew.rounds[0]?.passed !== false ||
  !doubleNew.log.includes("the closed roster sends no account reads")
) {
  console.error("A timing control missed its expected result or assertion");
  process.exitCode = 1;
}
