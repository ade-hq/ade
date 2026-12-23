import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

// Use the existing hosted Vitest suite. The CLI is plain Node ESM.
interface Model {
  release_date?: string;
  cost: Record<string, unknown>;
}
type Site = Record<
  "anthropic" | "openai" | "google",
  { models: Record<string, Model> }
>;
interface Rate {
  model: string;
  from: string;
  micros_per_mtok: Record<string, number>;
}
interface Result {
  code: number;
  text: string;
  error?: string;
}
const script = new URL("../../scripts/ci/price-check.mjs", import.meta.url)
  .href;
const {
  priceCheck,
}: {
  priceCheck: (
    rates: unknown,
    day: string,
    fetchSite: () => Promise<Response>,
  ) => Promise<Result>;
} = await import(script);

// Cut from https://models.dev/api.json and from rates.json on 2026-12-23.
const fixture = (name: string) =>
  readFileSync(
    new URL(`../../scripts/ci/fixtures/price-check/${name}`, import.meta.url),
    "utf8",
  );
const rates: Rate[] = JSON.parse(fixture("rates.json"));
const answer = (body: string, status = 200) =>
  priceCheck(rates, "2027-01-01", async () => new Response(body, { status }));

function check(
  change: (site: Site) => void = () => {},
  day = "2027-01-01",
  entries = rates,
) {
  const site: Site = JSON.parse(fixture("models.json"));
  change(site);
  return priceCheck(entries, day, async () => Response.json(site));
}
function model(site: Site, maker: keyof Site, id: string): Model {
  const found = site[maker].models[id];
  if (!found) throw new Error(`${id} is not in the fixture`);
  return found;
}

test("reports an altered price and only that model", async () => {
  const same = await check();
  expect(same.code).toBe(0);
  expect(same.text).toContain(
    "4 entries of rates.json compared: no differences.",
  );

  const altered = await check((site) => {
    model(site, "anthropic", "claude-opus-5-5").cost.output = 25;
  });
  expect(altered.code).toBe(1);
  expect(altered.error).toBe("1 model price differs from models.dev");
  expect(altered.text).toMatch(
    /\| anthropic \| claude-opus-5-5 \| same +\| 20 \/ 25 \| same +\| same +\|/,
  );
  expect(altered.text).not.toContain("| openai");
});

test("compares a cache write only where the maker charges for it", async () => {
  const gone = await check((site) => {
    delete model(site, "openai", "gpt-6-luna").cost.cache_write;
  });
  expect(gone.code).toBe(1);
  expect(gone.text).toContain("| 0.125 / none |");

  const added = await check((site) => {
    model(site, "openai", "gpt-5.2").cost.cache_write = 2;
  });
  expect(added.code).toBe(1);
  expect(added.text).toContain("| 1.75 / 2 ");
});

test("lists a price that our later entry has, without a failure", async () => {
  const { code, text, error } = await check(undefined, "2026-12-31");
  expect(code).toBe(0);
  expect(error).toBeUndefined();
  expect(text).toContain(
    "4 entries of rates.json compared: 1 differs only until our known price change.",
  );
  expect(text).toContain("Price known, ours changes to it on the date shown");
  expect(text).toMatch(
    /\| google \| gemini-3\.6-flash \| 0\.75 \/ 1\.5 \| 3\.75 \/ 7\.5 \| 0\.075 \/ 0\.15 \| - +\| 2027-01-01 +\|/,
  );
});

test("fails when the later entry has another price, even one", async () => {
  const { code, text, error } = await check((site) => {
    model(site, "google", "gemini-3.6-flash").cost.output = 8;
  }, "2026-12-31");
  expect(code).toBe(1);
  expect(error).toBe("1 model price differs from models.dev");
  expect(text).toContain(
    "| google | gemini-3.6-flash | 0.75 / 1.5 | 3.75 / 8 ",
  );
  expect(text).not.toContain("Price known");
});

test("fails when the next entry has another price and only the one after it matches", async () => {
  const matching = rates.find(
    ({ model, from }) => model === "gemini-3.6-flash" && from === "2027-01-01",
  );
  if (!matching) throw new Error("The later entry is not in the fixture");
  const nearer = {
    ...matching,
    from: "2026-12-28",
    micros_per_mtok: { ...matching.micros_per_mtok, output: 5_000_000 },
  };
  const { code, text } = await check(undefined, "2026-12-23", [
    ...rates,
    nearer,
  ]);
  expect(code).toBe(1);
  expect(text).toContain("4 entries of rates.json compared: 1 differs.");
  expect(text).not.toContain("Price known");
});

test("does not list the model once the later entry is in force", async () => {
  const { code, text } = await check(undefined, "2027-01-01");
  expect(code).toBe(0);
  expect(text).toContain("compared: no differences.");
  expect(text).not.toContain("gemini-3.6-flash");
});

test("lists the models without a price, newest first, and counts the rest", async () => {
  const { text } = await check();
  expect(text).toContain(
    "- anthropic: claude-opus-5-6 (2026-12-21), claude-opus-5 (2026-07-24), claude-opus-4-8 (2026-05-28), claude-opus-4-7 (2026-04-14), claude-opus-4-6 (2026-02-04), and 1 more",
  );
  expect(text).not.toContain("gemini-3.7-flash");
});

test("names a priced model that models.dev does not list", async () => {
  const { code, text } = await check((site) => {
    delete site.openai.models["gpt-5.2"];
  });
  expect(code).toBe(0);
  expect(text).toContain("3 entries of rates.json compared");
  expect(text).toContain(
    "Not compared, models.dev does not list them: openai gpt-5.2.",
  );
});

test("fails with a clear message when the format changed", async () => {
  const changed = [
    await answer("<!doctype html>"),
    await answer("{}"),
    await check((site) => {
      site.google.models = {};
    }),
    await check((site) => {
      const { models } = site.openai;
      site.openai.models = Object.fromEntries(
        Object.entries(models).map(([id, value]) => [`openai/${id}`, value]),
      );
    }),
    await check((site) => {
      const { cost } = model(site, "openai", "gpt-6-luna");
      cost.prompt = cost.input;
      delete cost.input;
    }),
    await check((site) => {
      model(site, "openai", "gpt-6-luna").cost.cache_read = "0.01";
    }),
  ];
  for (const { code, text, error } of changed) {
    expect(code).toBe(2);
    expect(text).toContain("Nothing was compared.");
    expect(text).not.toContain("no differences");
    expect(error).toContain("https://models.dev/api.json changed its format");
  }
});

test("fails with a clear message when the site cannot be read", async () => {
  const refused = await priceCheck(rates, "2027-01-01", async () => {
    throw new TypeError("fetch failed", {
      cause: new Error("getaddrinfo ENOTFOUND models.dev"),
    });
  });
  const unavailable = await answer("", 503);
  for (const { code, text } of [refused, unavailable]) {
    expect(code).toBe(2);
    expect(text).toContain("Nothing was compared.");
    expect(text).not.toContain("no differences");
  }
  expect(refused.error).toContain("could not be read: getaddrinfo ENOTFOUND");
  expect(unavailable.error).toContain("could not be read: HTTP 503");
});
