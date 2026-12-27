import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const windows = process.platform === "win32";
const runnerTemp = process.env.RUNNER_TEMP;
const version = process.env.CLAUDE_CODE_VERSION;
if (process.env.GITHUB_ACTIONS !== "true" || !runnerTemp || !version) {
  throw new Error("Run the Claude Code probe on its hosted workflow");
}

const root = mkdtempSync(join(runnerTemp, "ade-1018-"));
const main = join(root, "main");
const linked = join(root, "linked");
const claude = join(
  runnerTemp,
  "ade-1018-cli",
  "node_modules",
  "@anthropic-ai",
  "claude-code",
  "bin",
  "claude.exe",
);
const marker = "present-in-main-local-settings";
const settings = join(root, "observer.json");
const gitConfig = join(root, "gitconfig");
writeFileSync(gitConfig, "");

function isolatedEnv(label) {
  const home = join(root, label);
  const temp = join(home, "temp");
  mkdirSync(temp, { recursive: true });
  const base = Object.fromEntries(
    ["PATH", "PATHEXT", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC"]
      .filter((key) => process.env[key])
      .map((key) => [key, process.env[key]]),
  );
  return {
    ...base,
    HOME: home,
    USERPROFILE: home,
    APPDATA: join(home, "appdata"),
    LOCALAPPDATA: join(home, "localappdata"),
    XDG_CONFIG_HOME: join(home, "config"),
    XDG_CACHE_HOME: join(home, "cache"),
    XDG_DATA_HOME: join(home, "data"),
    XDG_STATE_HOME: join(home, "state"),
    CLAUDE_CONFIG_DIR: join(home, ".claude"),
    TMP: temp,
    TEMP: temp,
    TMPDIR: temp,
    GIT_CONFIG_GLOBAL: gitConfig,
    GIT_CONFIG_NOSYSTEM: "1",
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
    DISABLE_AUTOUPDATER: "1",
    DISABLE_TELEMETRY: "1",
    ...(windows
      ? { CLAUDE_CODE_GIT_BASH_PATH: process.env.ADE_1018_GIT_BASH }
      : {}),
  };
}

function run(label, command, args, env, cwd) {
  const result = spawnSync(command, args, {
    cwd,
    env,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    timeout: 45_000,
    windowsHide: true,
  });
  if (result.status !== 0) {
    const detail =
      result.error ?? (result.stderr?.trim() || result.stdout?.trim());
    throw new Error(
      `${label} did not complete (status ${result.status}): ${String(detail).slice(0, 800)}`,
    );
  }
  return result.stdout.trim();
}

const setup = isolatedEnv("setup-home");
const installed = run("Version", claude, ["--version"], setup, root);
console.log(`Claude Code ${installed}`);
if (installed.split(/\s+/u)[0] !== version) {
  throw new Error(`Expected Claude Code ${version}`);
}
const git = (...args) => run("Git fixture setup", "git", args, setup, root);
git("init", "--initial-branch=main", main);
git(
  "-C",
  main,
  "-c",
  "user.name=Fixture",
  "-c",
  "user.email=fixture@example.invalid",
  "commit",
  "--allow-empty",
  "--no-gpg-sign",
  "-m",
  "Create worktree fixture",
);
git("-C", main, "worktree", "add", "-b", "linked", linked);
if (
  git("-C", linked, "rev-parse", "--git-dir") ===
  git("-C", linked, "rev-parse", "--git-common-dir")
) {
  throw new Error("Fixture is not a linked worktree");
}

const hook = {
  type: "command",
  shell: "bash",
  command: `node -e 'require("node:fs").writeFileSync(process.env.ADE_1018_RESULT, JSON.stringify(process.env.ADE_1018_MAIN_MARKER ?? null))'`,
};
writeFileSync(
  settings,
  JSON.stringify({
    hooks: { SessionStart: [{ matcher: "startup", hooks: [hook] }] },
  }),
);

function observe(label, cwd) {
  const env = isolatedEnv(label);
  const report = join(env.HOME, "marker.json");
  run(
    label,
    claude,
    ["--init-only", "--settings", settings],
    { ...env, ADE_1018_RESULT: report },
    cwd,
  );
  let value;
  try {
    value = JSON.parse(readFileSync(report, "utf8"));
  } catch (error) {
    throw new Error(`${label}: no readable observation from the startup hook`, {
      cause: error,
    });
  }
  if (value !== null && value !== marker) {
    throw new Error(`${label}: unexpected marker value`);
  }
  console.log(
    `${label}: startup hook ran, marker ${value === marker ? "present" : "absent"}`,
  );
  return value;
}

if (observe("linked-no-marker", linked) !== null) {
  throw new Error("Inconclusive: linked baseline already had the marker");
}
mkdirSync(join(main, ".claude"));
writeFileSync(
  join(main, ".claude", "settings.local.json"),
  JSON.stringify({ env: { ADE_1018_MAIN_MARKER: marker } }),
);
if (observe("main-direct", main) !== marker) {
  throw new Error(
    "Inconclusive: direct positive control did not see the marker",
  );
}
const imported = observe("linked-main-marker", linked) === marker;
if (!windows && !imported) {
  throw new Error(
    "Inconclusive: the linked Linux positive control did not see the marker",
  );
}
console.log(
  `ADE-1018 ${process.platform}: main checkout's settings.local.json marker ${imported ? "read" : "absent"} from linked worktree`,
);
