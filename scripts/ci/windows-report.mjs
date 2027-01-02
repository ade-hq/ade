import { stripVTControlCharacters } from "node:util";

export const linesOf = (log) =>
  stripVTControlCharacters(log).replaceAll("\r", "").split("\n");

// The test programs in what `cargo test` printed, each as its lines from `Running` on.
export function programsOf(lines) {
  const starts = lines.flatMap((line, at) =>
    /^ {5}Running .+ \(.+\)$|^ {3}Doc-tests \S+$/.test(line) ? [at] : [],
  );
  return starts.map((start, at) => lines.slice(start, starts[at + 1]));
}

// The number of tests a program announced, and the passed, failed, ignored and measured ones of
// its result in the line `end`. A test may start the program again and print that run's lines
// too, so the result is the program's own only when `complete`: the two numbers agree.
export function countsOf(lines) {
  const announced = lines
    .map((line) => line.match(/^running (\d+) tests?$/))
    .find(Boolean)?.[1];
  const end = lines.findLastIndex((line) => line.startsWith("test result: "));
  const counts = lines[end]
    ?.match(
      /^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured;/,
    )
    ?.slice(1)
    .map(Number);
  const complete =
    counts?.reduce((sum, count) => sum + count) === Number(announced);
  return { announced, end, counts, complete };
}

export function failureNamesOf(lines, end) {
  const start = lines.lastIndexOf("failures:", end);
  if (start < 0) return [];
  return lines
    .slice(start + 1, end)
    .flatMap(
      (line) => line.match(/^ {4}(\S.*?)(?: - should panic)?$/)?.[1] ?? [],
    );
}

// A raw stderr record can arrive between the name and the result. Remove the record
// and allow the harness's result to continue on the next line.
export function outcomesOf(lines) {
  const left = new Map();
  const output = lines
    .filter((line) => {
      const record = line.match(
        /^(nested harness )?left out, \d+ so far: (\S+): (.+)$/,
      );
      if (!record) return true;
      const [, nested, name, reason] = record;
      if (!nested) left.set(name, reason);
      return false;
    })
    .join("\n");
  const results = new Map();
  for (const [, name, result] of output.matchAll(
    /^test (\S+)(?: - should panic)? \.\.\.[ \t\n]*(ok|FAILED|ignored)/gm,
  )) {
    const previous = results.get(name);
    // An ignored service can run in a child of another test and print ok there.
    if (previous !== "FAILED" && !(previous === "ignored" && result === "ok"))
      results.set(name, result);
  }
  const { announced, counts, complete, end } = countsOf(lines);
  // The final failure list also covers a result line interrupted by unrelated
  // output. A failure wins even when the body wrote a record before panicking.
  if (complete && counts[1])
    for (const name of failureNamesOf(lines, end)) results.set(name, "FAILED");
  const number = (result) =>
    [...results.values()].filter((value) => value === result).length;
  const passingNames = number("ok");
  const unnamed = left.delete("<unnamed>");
  let unmatched = false;
  for (const name of left.keys()) {
    unmatched ||= !results.has(name);
    if (results.get(name) !== "ok") left.delete(name);
  }
  // A complete count can still have an interrupted result line or foreign child output.
  let skipProblem;
  if (unnamed) skipProblem = "a skip record has no test name";
  else if (
    complete &&
    (left.size > counts[0] || (left.size && passingNames > counts[0]))
  )
    skipProblem = "skip records cannot be assigned to the parent harness";
  else if (complete && unmatched && passingNames < counts[0])
    skipProblem =
      "a skip record has no matching result and a pass line is missing";
  if (skipProblem) left.clear();
  const failed = complete ? counts[1] : number("FAILED");
  const ignored = complete ? counts[2] : number("ignored");
  const ran = complete ? counts[0] + failed + counts[3] : passingNames + failed;
  return {
    ran: ran - left.size,
    failed,
    ignored,
    left,
    results,
    skipProblem,
    lost: complete ? 0 : Math.max(0, Number(announced ?? 0) - results.size),
    complete,
  };
}
