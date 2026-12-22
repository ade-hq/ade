// Compares the prices of crates/ade-core/src/usage/rates.json with models.dev
// and lists the models of the same makers that have no price there. It only
// reports: a new or changed entry still needs the evidence of usage.md 5.11.
//
//   node scripts/ci/price-check.mjs [YYYY-MM-DD]
//
// The date (UTC, today by default) selects our entries in force; models.dev
// always gives its prices of now.
//
// An entry that differs only until a later entry of the same model, which has
// exactly the prices of models.dev, is listed apart and is no failure.
//
// Exit codes: 0, no other price differs; 1, at least one does; 2, nothing was
// compared, because the site or its format failed.
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const SITE = "https://models.dev/api.json";
const TIME_LIMIT_MS = 30_000;
const NEWEST = 5;
const RATES = new URL(
  "../../crates/ade-core/src/usage/rates.json",
  import.meta.url,
);
const makers = {
  claude_code: "anthropic",
  codex: "openai",
  antigravity: "google",
};
const columns = [
  ["input", "Input"],
  ["output", "Output"],
  ["cache_read", "Cache read"],
  ["cache_write", "Cache write"],
];

const isObject = (value) =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const count = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const dollars = (micros) =>
  micros === undefined ? "none" : String(micros / 1_000_000);

function inForce(rates, day) {
  const current = new Map();
  for (const rate of rates) {
    if (!Object.hasOwn(makers, rate.client))
      throw new Error(`rates.json: no maker is known for ${rate.client}`);
    const key = `${rate.client} ${rate.model}`;
    if (rate.from <= day && !(current.get(key)?.from > rate.from))
      current.set(key, rate);
  }
  return [...current.values()];
}

async function download(fetchSite) {
  let body;
  try {
    const response = await fetchSite(SITE, {
      signal: AbortSignal.timeout(TIME_LIMIT_MS),
    });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    body = await response.text();
  } catch (error) {
    const reason = error.cause?.message || error.message;
    throw new Error(`${SITE} could not be read: ${reason}`);
  }
  try {
    return JSON.parse(body);
  } catch {
    throw new Error(`${SITE} changed its format: the answer is not JSON`);
  }
}

function modelsOf(site, maker) {
  const models = site?.[maker]?.models;
  if (
    !isObject(models) ||
    !Object.keys(models).length ||
    !Object.values(models).every(isObject)
  )
    throw new Error(`${SITE} changed its format: no models under ${maker}`);
  return models;
}

// Whole micro-USD per million tokens, as in rates.json.
function micros(id, cost, field) {
  const price = cost?.[field];
  const optional = field.startsWith("cache_");
  if (price === undefined && isObject(cost) && optional) return undefined;
  if (typeof price !== "number" || !(price >= 0))
    throw new Error(`${SITE} changed its format: ${id} has no ${field} price`);
  return Math.round(price * 1_000_000);
}

function compare(rate, cost) {
  const ours = rate.micros_per_mtok;
  const cells = columns.map(([field]) => {
    const theirs = micros(rate.model, cost, field);
    // Our table holds the input price where the maker does not charge for a
    // cache write, and models.dev then has no such price.
    if (
      field === "cache_write" &&
      theirs === undefined &&
      ours.cache_write === ours.input
    )
      return "-";
    return theirs === ours[field]
      ? "same"
      : `${dollars(ours[field])} / ${dollars(theirs)}`;
  });
  return cells.some((cell) => cell.includes("/")) ? cells : null;
}

// Padded, so that the same Markdown reads as plain text in the log.
function table(rows) {
  const widths = rows[0].map((_, i) =>
    Math.max(...rows.map((row) => row[i].length)),
  );
  const line = (row) =>
    `| ${row.map((cell, i) => cell.padEnd(widths[i])).join(" | ")} |`;
  const [head, ...body] = rows;
  return [
    line(head),
    line(widths.map((width) => "-".repeat(width))),
    ...body.map(line),
  ];
}

function report(rates, site, day) {
  const entries = inForce(rates, day);
  const differences = [];
  const announced = [];
  const absent = [];
  const unpriced = [];
  for (const [client, maker] of Object.entries(makers)) {
    const models = modelsOf(site, maker);
    const priced = entries.filter((rate) => rate.client === client);
    const missing = priced.filter((rate) => !Object.hasOwn(models, rate.model));
    if (priced.length && missing.length === priced.length)
      throw new Error(
        `${SITE} changed its format: none of our ${maker} models is there`,
      );
    absent.push(...missing.map((rate) => `${maker} ${rate.model}`));
    for (const rate of priced) {
      if (missing.includes(rate)) continue;
      const { cost } = models[rate.model];
      const cells = compare(rate, cost);
      if (!cells) continue;
      const row = [maker, rate.model, ...cells];
      const next = rates
        .filter(
          (later) =>
            later.client === client &&
            later.model === rate.model &&
            later.from > day &&
            !compare(later, cost),
        )
        .map((later) => later.from)
        .sort()[0];
      if (next) announced.push([...row, next]);
      else differences.push(row);
    }

    const known = new Set(priced.map((rate) => rate.model));
    const others = Object.entries(models)
      .filter(([id, model]) => !known.has(id) && model.status !== "deprecated")
      .map(([id, model]) => [id, String(model.release_date ?? "")])
      .sort(([, a], [, b]) => b.localeCompare(a));
    if (!others.length) continue;
    const newest = others
      .slice(0, NEWEST)
      .map(([id, date]) => `${id} (${date || "no date"})`);
    const rest = others.length - newest.length;
    unpriced.push(
      `- ${maker}: ${newest.join(", ")}${rest ? `, and ${rest} more` : ""}`,
    );
  }

  const compared = entries.length - absent.length;
  const verdict = [];
  if (differences.length)
    verdict.push(count(differences.length, "differs", "differ"));
  if (announced.length)
    verdict.push(
      `${count(announced.length, "differs", "differ")} only until our known price change`,
    );
  const head = ["Maker", "Model", ...columns.map(([, title]) => title)];
  const lines = [
    `# Model prices against models.dev, ${day}`,
    "",
    `${count(compared, "entry", "entries")} of rates.json compared: ${verdict.join(", ") || "no differences"}.`,
  ];
  if (differences.length)
    lines.push(
      "",
      "USD per million tokens, ours / models.dev:",
      "",
      ...table([head, ...differences]),
    );
  if (announced.length)
    lines.push(
      "",
      "Price known, ours changes to it on the date shown (USD per million tokens, ours / models.dev):",
      "",
      ...table([[...head, "Ours changes on"], ...announced]),
    );
  if (absent.length)
    lines.push(
      "",
      `Not compared, models.dev does not list them: ${absent.join(", ")}.`,
    );
  if (unpriced.length)
    lines.push(
      "",
      "Offered without a price in rates.json, newest first, deprecated ones left out:",
      "",
      ...unpriced,
    );
  return { differences, absent, text: lines.join("\n") };
}

export async function priceCheck(rates, day, fetchSite = fetch) {
  try {
    const { differences, text } = report(rates, await download(fetchSite), day);
    return differences.length
      ? {
          code: 1,
          text,
          error: `${count(differences.length, "model price differs", "model prices differ")} from models.dev`,
        }
      : { code: 0, text };
  } catch (error) {
    return {
      code: 2,
      text: `# Model prices against models.dev, ${day}\n\nNothing was compared. ${error.message}`,
      error: `Nothing was compared. ${error.message}`,
    };
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const day = process.argv[2] ?? new Date().toISOString().slice(0, 10);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day) || Number.isNaN(Date.parse(day)))
    throw new Error("The date must be YYYY-MM-DD");
  const { rates } = JSON.parse(readFileSync(RATES, "utf8"));
  const { code, text, error } = await priceCheck(rates, day);
  console.log(text);
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n`);
  if (error && process.env.GITHUB_ACTIONS)
    console.log(`::error title=Model prices::${error}`);
  process.exitCode = code;
}
