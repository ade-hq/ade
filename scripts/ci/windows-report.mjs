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

// A raw stderr record can arrive between the name and the result. Remove the record
// and allow the harness's result to continue on the next line.
export function outcomesOf(lines) {
  const left = new Map();
  const output = lines
    .filter((line) => {
      const record = line.match(/^left out, \d+ so far: (\S+): (.+)$/);
      if (!record) return true;
      left.set(record[1], record[2]);
      return false;
    })
    .join("\n");
  const results = new Map();
  for (const [, name, result] of output.matchAll(
    /^test (\S+) \.\.\.[ \t\n]*(ok|FAILED|ignored)/gm,
  )) {
    const previous = results.get(name);
    // An ignored service can run in a child of another test and print ok there.
    if (previous !== "FAILED" && !(previous === "ignored" && result === "ok"))
      results.set(name, result);
  }
  const { announced, counts, complete, end } = countsOf(lines);
  // The final failure list also covers a result line interrupted by unrelated
  // output. A failure wins even when the body wrote a record before panicking.
  const lastFailureList = lines.lastIndexOf("failures:", end);
  if (complete && counts[1] && lastFailureList >= 0) {
    for (const line of lines.slice(lastFailureList + 1, end)) {
      const name = line.match(/^ {4}(\S+)$/)?.[1];
      if (name) results.set(name, "FAILED");
    }
  }
  for (const name of left.keys()) {
    const result = results.get(name);
    if (result !== "ok" && !(complete && result === undefined))
      left.delete(name);
  }
  const number = (result) =>
    [...results.values()].filter((value) => value === result).length;
  const failed = complete ? counts[1] : number("FAILED");
  const ignored = complete ? counts[2] : number("ignored");
  const ran = complete ? counts[0] + failed + counts[3] : number("ok") + failed;
  return {
    ran: ran - left.size,
    failed,
    ignored,
    left,
    results,
    lost: complete ? 0 : Math.max(0, Number(announced ?? 0) - results.size),
    complete,
  };
}
