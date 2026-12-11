// S11-f demo data for «Навыки и MCP», one state per demo dataset: the usual
// machine (Rulesync and Basic Memory found, a writable layer line), the worst
// case (long names, every blocker of 1.5, a paused and a failed home, an
// unverified Basic Memory) and a machine where nothing was found, where
// nothing is on until the owner turns it on. Item descriptions are what the
// items' own files say, so they stay as written; every label the screens
// show comes from the dictionaries.
import type { DemoDataset } from "../data/demo-fixtures";
import type {
  CatalogueItem,
  CatalogueServer,
  CatalogueState,
  ItemKind,
  OwnItem,
  Question,
} from "./model";

const DATA = "~/.local/share/ade";
/** The line holds absolute paths only (1.5), so the demo's line names a home. */
const HOME = "/home/user";
const LAYER = `${HOME}/.local/share/ade/rulesync-layer`;
const OWN_RULESYNC = `${HOME}/.config/rulesync`;
const REVISION = "4c1e9a07d2b35f6e";
const OLDER = "9b07d3e5a1c4f288";

function filePath(root: string, kind: ItemKind, name: string): string {
  return kind === "skill"
    ? `${root}/skills/${name}/SKILL.md`
    : `${root}/rules/${name}.md`;
}

function item(
  name: string,
  kind: ItemKind,
  on: boolean,
  bundle: string | null,
  description: string,
): CatalogueItem {
  return {
    name,
    kind,
    on,
    bundle,
    description,
    // ADE's source keeps Rulesync's input layout (homes.md 1.6).
    path: filePath(`${DATA}/source/.rulesync`, kind, name),
  };
}

function items(): CatalogueItem[] {
  return [
    item(
      "code-review",
      "skill",
      true,
      "dev",
      "Review a diff for correctness bugs and broken project rules.",
    ),
    item(
      "debugging",
      "skill",
      true,
      "dev",
      "Find the cause of a failure from logs and a minimal reproduction.",
    ),
    item(
      "git-worktrees",
      "skill",
      true,
      "dev",
      "Work on several branches at once in worktrees beside the project.",
    ),
    item(
      "test-strategy",
      "skill",
      true,
      "dev",
      "Keep tests strict where defects cost money or data.",
    ),
    item(
      "figma-to-code",
      "skill",
      false,
      "design",
      "Build a screen from a Figma frame with the project's own components.",
    ),
    item(
      "ui-review",
      "skill",
      false,
      "design",
      "Check a page at phone and desktop widths against the design system.",
    ),
    item(
      "game-design",
      "skill",
      false,
      "games",
      "Keep a short game design document: loops, systems, balance.",
    ),
    item(
      "level-blockout",
      "skill",
      false,
      "games",
      "Block out a level, then pace it along the critical path.",
    ),
    item(
      "plain-writing",
      "skill",
      true,
      null,
      "Write plain, specific prose without filler.",
    ),
    item(
      "commit-messages",
      "rule",
      true,
      null,
      "One subject line saying what changed and why.",
    ),
    item(
      "no-secrets",
      "rule",
      true,
      null,
      "Never print or commit keys, tokens or credentials.",
    ),
    item(
      "report-format",
      "rule",
      false,
      "reports",
      "Reports end with what changed, checks, risks and a ready line.",
    ),
    item(
      "reply-language",
      "rule",
      false,
      "reports",
      "Answer in the language the owner writes in.",
    ),
  ];
}

function own(name: string, kind: ItemKind, root = OWN_RULESYNC): OwnItem {
  return { name, kind, path: filePath(`${root}/.rulesync`, kind, name) };
}

function ownItems(): OwnItem[] {
  return [
    own("code-review", "skill"),
    own("changelog", "skill"),
    own("deploy-checklist", "skill"),
    own("docker-compose", "skill"),
    own("postgres-migrations", "skill"),
    own("chat-bots", "skill"),
    own("fedora-workstation", "rule"),
    own("git-policy", "rule"),
    own("no-emoji", "rule"),
  ];
}

function servers(): CatalogueServer[] {
  return [
    { name: "github", on: true, place: "everywhere", codex_oauth: false },
    { name: "context7", on: true, place: "projects", codex_oauth: false },
    { name: "figma", on: false, place: "projects", codex_oauth: true },
    {
      name: "chrome-devtools",
      on: false,
      place: "projects",
      codex_oauth: false,
    },
  ];
}

function questions(): Question[] {
  return [
    {
      id: "work",
      many: true,
      options: [
        {
          id: "dev",
          adds: {
            bundles: ["dev", "reports"],
            servers: ["context7"],
            memory: false,
          },
        },
        {
          id: "design",
          adds: { bundles: ["design"], servers: ["figma"], memory: false },
        },
        {
          id: "games",
          adds: { bundles: ["games"], servers: [], memory: false },
        },
      ],
    },
    {
      id: "memory",
      many: false,
      options: [{ id: "on", adds: { bundles: [], servers: [], memory: true } }],
    },
  ];
}

function usual(): CatalogueState {
  return {
    found: {
      rulesync: {
        source: "~/.config/rulesync",
        version: "43.20.0",
        homes: ["~/.claude", "~/.codex"],
      },
      memory: {
        version: "1.1.0",
        verified: true,
        program: "~/.local/bin/basic-memory",
        config_dir: "~/.basic-memory",
        project_root: null,
        projects: ["main", "notes", "ade-granit"],
      },
      servers: [
        { name: "basic-memory", home: "~/.claude", memory: true },
        { name: "basic-memory", home: "~/.codex", memory: true },
        { name: "chrome-devtools", home: "~/.claude", memory: false },
        { name: "sentry", home: "~/.codex", memory: false },
      ],
      items: ownItems(),
    },
    setup: {
      layer: "layer",
      memory: "owner",
      answered: ["work", "memory"],
      done: true,
    },
    layer: {
      state: "written",
      line: {
        base_file: `${OWN_RULESYNC}/rulesync.jsonc`,
        working_folder: OWN_RULESYNC,
        local_file: `${OWN_RULESYNC}/rulesync.local.jsonc`,
        roots: [LAYER, `${OWN_RULESYNC}/.rulesync`],
        content: `{\n  "inputRoots": [\n    "${LAYER}",\n    "${OWN_RULESYNC}/.rulesync"\n  ]\n}\n`,
      },
      blockers: [],
      revision: REVISION,
      remnants: [
        {
          item: "old-deploy",
          path: "~/.claude/skills/old-deploy",
          folded: false,
        },
        { item: "release-notes", path: "~/.codex/AGENTS.md", folded: true },
      ],
    },
    items: items(),
    servers: servers(),
    memory: false,
    revision: REVISION,
    data_dir: DATA,
    homes: [
      {
        kind: "ade",
        id: "claude-1",
        name: "claude-1",
        client: "claude_code",
        revision: REVISION,
        projection: { state: "ok", reason: null, paths: [] },
        running: 1,
      },
      {
        kind: "ade",
        id: "codex-1",
        name: "codex-1",
        client: "codex",
        revision: OLDER,
        projection: { state: "waiting", reason: "client_running", paths: [] },
        running: 3,
      },
      {
        kind: "ade",
        id: "qwen-1",
        name: "qwen-1",
        client: "qwen_code",
        revision: OLDER,
        projection: {
          state: "paused",
          reason: "foreign_write",
          paths: [
            `${HOME}/.local/share/ade/accounts/qwen-1/.qwen/settings.json`,
          ],
        },
        running: 0,
      },
      {
        kind: "external",
        id: "own-claude",
        name: "~/.claude",
        client: "claude_code",
        layer: {
          revision: REVISION,
          present: 9,
          missing: 0,
          changed: 1,
          unverified: 0,
        },
      },
      {
        kind: "external",
        id: "own-codex",
        name: "~/.codex",
        client: "codex",
        layer: {
          revision: OLDER,
          present: 0,
          missing: 0,
          changed: 3,
          unverified: 0,
        },
      },
    ],
    questions: questions(),
    shared: { name: "Общая", projects: ["Гранит", "Синица"] },
    projects: {
      lotos: {
        memory: "on",
        scope: "own",
        servers: { figma: "on" },
        memory_project: "ade-lotos",
      },
    },
  };
}

const LONG_ROOT = `${HOME}/Documents/очень-длинная-папка-с-настройками-агентов-для-всех-проектов-компании/rulesync`;

function worst(): CatalogueState {
  const base = usual();
  return {
    ...base,
    found: {
      rulesync: {
        source: LONG_ROOT,
        version: null,
        homes: ["~/.claude", "~/.codex", "~/.qwen", "~/.gemini"],
      },
      memory: {
        version: "1.3.0",
        verified: false,
        program: "~/.local/share/uv/tools/basic-memory/bin/basic-memory",
        config_dir: "~/.config/basic-memory",
        project_root: "~/Заметки",
        projects: ["main"],
      },
      servers: [
        { name: "basic-memory", home: "~/.claude", memory: true },
        { name: "context7", home: "~/.gemini", memory: false },
      ],
      items: [
        ...ownItems().map((entry) => own(entry.name, entry.kind, LONG_ROOT)),
        own(
          "a-skill-of-his-with-a-very-long-name-for-the-company-wide-release-process",
          "skill",
          LONG_ROOT,
        ),
        ...Array.from({ length: 36 }, (_, index) =>
          own(
            `team-skill-${String(index + 1).padStart(2, "0")}`,
            "skill",
            LONG_ROOT,
          ),
        ),
      ],
    },
    setup: { layer: "layer", memory: "bundled", answered: [], done: true },
    layer: {
      state: "shown",
      line: {
        base_file: `${LONG_ROOT}/rulesync.jsonc`,
        working_folder: LONG_ROOT,
        local_file: `${LONG_ROOT}/rulesync.local.jsonc`,
        // The relative `./.rulesync` resolved against his file's folder, as 1.5 shows it.
        roots: [
          LAYER,
          `${LONG_ROOT}/.rulesync`,
          `${HOME}/shared/agent-rules/.rulesync`,
        ],
        content: `{\n  "inputRoots": [\n    "${LAYER}",\n    "${LONG_ROOT}/.rulesync",\n    "${HOME}/shared/agent-rules/.rulesync"\n  ]\n}\n`,
      },
      blockers: [
        { kind: "relative_entry", entry: "./.rulesync" },
        { kind: "second_base_file", file: "rulesync.work.jsonc" },
        { kind: "global_key", file: "base" },
        { kind: "version_unknown" },
      ],
      revision: REVISION,
      remnants: [],
    },
    items: [
      ...items(),
      item(
        "integrations-with-payment-gateways-of-farm-cooperatives-and-regional-marketplaces",
        "skill",
        true,
        null,
        "Connect a farm cooperative's shop to regional marketplaces and their payment gateways, with refunds, partial captures, split payouts and the reconciliation reports each gateway expects at the end of the day.",
      ),
    ],
    servers: [
      ...servers(),
      {
        name: "mcp-server-for-the-internal-analytics-warehouse-of-the-company",
        on: true,
        place: "projects",
        codex_oauth: true,
      },
    ],
    homes: [
      ...base.homes,
      {
        kind: "ade",
        id: "codex-2",
        name: "codex-2-очень-длинное-имя-аккаунта-для-проверки-переноса",
        client: "codex",
        revision: null,
        projection: {
          state: "failed",
          reason: "unexpected_output",
          paths: [],
        },
        running: 0,
      },
      {
        kind: "ade",
        id: "antigravity-1",
        name: "antigravity-1",
        client: "antigravity",
        revision: null,
        projection: { state: "never", reason: null, paths: [] },
        running: 0,
      },
      {
        kind: "external",
        id: "own-qwen",
        name: "~/.qwen",
        client: "qwen_code",
        layer: {
          revision: null,
          present: 0,
          missing: 0,
          changed: 0,
          unverified: 11,
        },
      },
    ],
    shared: {
      name: "Общая память всех проектов отдела разработки и дизайна",
      projects: [
        "Интеграция платёжного шлюза фермерских хозяйств",
        "Гранит",
        "Синица",
      ],
    },
  };
}

/** Nothing found and nothing on: only the owner's answers or switches turn anything on. */
function nothingFound(): CatalogueState {
  const base = usual();
  return {
    ...base,
    found: { rulesync: null, memory: null, servers: [], items: [] },
    setup: { layer: null, memory: null, answered: [], done: false },
    layer: null,
    items: items().map((entry) => ({ ...entry, on: false })),
    servers: servers().map((entry) => ({ ...entry, on: false })),
    memory: false,
    homes: base.homes.filter((home) => home.kind === "ade"),
    projects: {},
  };
}

export function demoCatalogueState(dataset: DemoDataset): CatalogueState {
  switch (dataset) {
    case "worst":
      return worst();
    case "empty":
      return nothingFound();
    case "demo":
    case "one":
      return usual();
  }
}
