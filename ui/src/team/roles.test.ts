// The role form's checks and forecast (ADE-10m): what «Да» may add and what
// the form says it will cost. A wrong answer here starts a role on a spent
// account or adds a second role under a name the team already has.
import { describe, expect, test } from "vitest";
import { catalogs, language, setLanguage } from "../strings";
import { shownRoleTitle } from "./role-titles";
import {
  emptyDraft,
  forecast,
  formErrors,
  nameProblem,
  nothingPlanned,
  plannedShares,
  roomiestAccount,
  standingModel,
  toChoice,
  type RoleDraft,
} from "./roles";
import {
  availableRoleName,
  roleAreaNames,
  type RoleOptions,
} from "./team-source";

const options: RoleOptions = {
  accounts: [
    { name: "claude-1", client: "claude", fiveHour: 62, week: 41 },
    { name: "claude-2", client: "claude", fiveHour: 8, week: 12 },
    {
      name: "claude-3",
      client: "claude",
      fiveHour: 100,
      week: 5,
      reset: "13:00",
    },
    { name: "codex-1", client: "codex", fiveHour: 20, week: 70 },
  ],
  models: {
    claude: ["Sonnet 5.5", "Opus 5.5"],
    codex: ["GPT-6.2"],
    antigravity: [],
    qwen: [],
  },
  costs: [
    { client: "claude", model: "Opus 5.5", weekShare: 14, usd7d: 41 },
    { client: "codex", model: "GPT-6.2", weekShare: 12, usd7d: 34 },
  ],
};

const draft = (patch: Partial<RoleDraft> = {}): RoleDraft => ({
  area: "marketing",
  customName: "",
  client: "claude",
  model: "Opus 5.5",
  account: "claude-2",
  reason: "channel",
  instruction: "",
  ...patch,
});

describe("standingModel", () => {
  test("takes Claude Opus wherever it stands in the list", () => {
    expect(standingModel(options)).toEqual({
      client: "claude",
      model: "Opus 5.5",
    });
  });

  test("without Opus takes the first model of the first client that has one", () => {
    expect(
      standingModel({
        models: { claude: [], codex: ["GPT-6.2"], antigravity: [], qwen: [] },
      }),
    ).toEqual({ client: "codex", model: "GPT-6.2" });
    expect(
      standingModel({
        models: { claude: [], codex: [], antigravity: [], qwen: [] },
      }),
    ).toBeNull();
  });
});

describe("roomiestAccount", () => {
  test("skips a spent account however little of its week it used", () => {
    expect(roomiestAccount(options, "claude", nothingPlanned)).toBe("claude-2");
  });

  test("counts the week the roles planned before this one take", () => {
    const planned = new Map([["claude-2", 30]]);
    expect(roomiestAccount(options, "claude", planned)).toBe("claude-1");
  });

  test("gives a spent account only when the client has no other", () => {
    const spent: RoleOptions = {
      ...options,
      accounts: [{ name: "only", client: "claude", fiveHour: 100, week: 3 }],
    };
    expect(roomiestAccount(spent, "claude", nothingPlanned)).toBe("only");
    expect(roomiestAccount(options, "qwen", nothingPlanned)).toBeNull();
  });
});

describe("forecast", () => {
  test("adds the model's week share to what the account uses now", () => {
    expect(forecast(options, draft(), nothingPlanned)).toMatchObject({
      before: 12,
      after: 26,
      room: "ok",
    });
  });

  test("a spent account has no room even with most of its week left", () => {
    expect(
      forecast(options, draft({ account: "claude-3" }), nothingPlanned).room,
    ).toBe("none");
  });

  test("a role that would run the week out has no room; 80 % and up is tight", () => {
    expect(
      forecast(
        options,
        draft({ account: "claude-1" }),
        new Map([["claude-1", 46]]),
      ).room,
    ).toBe("none");
    expect(
      forecast(
        options,
        draft({ account: "claude-1" }),
        new Map([["claude-1", 45]]),
      ).room,
    ).toBe("tight");
    expect(
      forecast(
        options,
        draft({ account: "claude-1" }),
        new Map([["claude-1", 24]]),
      ).room,
    ).toBe("ok");
  });

  test("an account of another client or no account has no room", () => {
    expect(
      forecast(options, draft({ account: "codex-1" }), nothingPlanned).room,
    ).toBe("none");
    expect(
      forecast(options, draft({ account: null }), nothingPlanned).room,
    ).toBe("none");
  });

  test("a model without a known cost says so instead of guessing", () => {
    expect(
      forecast(options, draft({ model: "Sonnet 5.5" }), nothingPlanned),
    ).toMatchObject({ before: 12, after: null, room: "unknown" });
  });
});

describe("nameProblem", () => {
  const team = [
    { name: "Лид", state: "working" as const },
    { name: "Маркетинг", state: "paused" as const },
  ];

  test("a name the team has, in any case, is taken; a paused one says so", () => {
    expect(nameProblem("  лид ", team)).toBe("taken");
    expect(nameProblem("МАРКЕТИНГ", team)).toBe("paused");
    expect(nameProblem("Дизайн", team)).toBeNull();
  });

  test("a saved Russian default reserves its displayed English name", () => {
    const saved = { title: "Разработка", legacy_title: "Development" };
    const oldRole = { name: shownRoleTitle(saved), state: "idle" as const };
    expect(shownRoleTitle({ title: saved.title })).toBe("Разработка");
    expect(nameProblem("Development", [oldRole])).toBe("taken");
    expect(availableRoleName("Development", [oldRole.name])).toBe(
      "Development 2",
    );
  });

  test("an empty name or one over 40 characters is refused", () => {
    expect(nameProblem("   ", team)).toBe("empty");
    expect(nameProblem("я".repeat(40), team)).toBeNull();
    expect(nameProblem("я".repeat(41), team)).toBe("long");
  });
});

describe("toChoice", () => {
  test("a built-in area is taken even when its saved name is in another language", () => {
    const previous = language();
    setLanguage("en");
    try {
      const team = [
        {
          name: catalogs.ru.team.roleForm.areas.marketing,
          standing: { area: "marketing" as const },
          state: "working" as const,
        },
      ];
      expect(formErrors(draft(), options, team, nothingPlanned).name).toBe(
        "taken",
      );
      expect(toChoice(draft(), options, team, nothingPlanned)).toBeNull();
    } finally {
      setLanguage(previous);
    }
  });

  test("gives the role only when every check passes", () => {
    expect(
      toChoice(draft({ reason: null }), options, [], nothingPlanned),
    ).toBeNull();
    expect(
      toChoice(draft({ account: "claude-3" }), options, [], nothingPlanned),
    ).toBeNull();
    expect(
      toChoice(
        draft(),
        options,
        [{ name: roleAreaNames.marketing, state: "working" }],
        nothingPlanned,
      ),
    ).toBeNull();
    expect(
      toChoice(
        draft({
          area: "other",
          customName: "  Аналитика  ",
          instruction: " x ",
        }),
        options,
        [],
        nothingPlanned,
      ),
    ).toEqual({
      area: "other",
      name: "Аналитика",
      client: "claude",
      model: "Opus 5.5",
      account: "claude-2",
      reason: "channel",
      instruction: "x",
    });
  });

  test("the form opens on the standing model and the roomiest account", () => {
    expect(emptyDraft(options, nothingPlanned)).toMatchObject({
      client: "claude",
      model: "Opus 5.5",
      account: "claude-2",
      reason: null,
    });
  });
});

describe("plannedShares", () => {
  test("sums the week each planned role takes per account", () => {
    const shares = plannedShares(options, [
      { client: "claude", model: "Opus 5.5", account: "claude-2" },
      { client: "claude", model: "Opus 5.5", account: "claude-2" },
      { client: "codex", model: "GPT-6.2", account: "codex-1" },
      { client: "claude", model: "Sonnet 5.5", account: "claude-1" },
    ]);
    expect([...shares]).toEqual([
      ["claude-2", 28],
      ["codex-1", 12],
    ]);
  });
});
