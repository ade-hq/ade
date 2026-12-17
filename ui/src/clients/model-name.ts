// Only recognize model families and suffixes that have a clear product name.
// A Claude alias identifies a family, since its version can vary by account.
const claudeFamilies = new Map([
  ["opus", "Opus"],
  ["sonnet", "Sonnet"],
  ["haiku", "Haiku"],
  ["fable", "Fable"],
]);

const claudeId = /^claude-([a-z]+)-(\d+)(?:-(\d))?(?:-\d{8})?(\[1m\])?$/;
const claudeAlias = /^(?:claude-)?(opus|sonnet|haiku|fable|opusplan)(\[1m\])?$/;
const gptId =
  /^gpt-(\d+(?:\.\d+)?o?)(?:-(?:(astra|luna|sol|terra|mini|nano|pro)|(codex)(?:-(mini|max))?))?(?:-\d{4}-\d{2}-\d{2})?$/;
const qwenId =
  /^qwen(\d+(?:\.\d+)?)(?:-(coder)(?:-(plus|flash))?|-(plus|flash|max|turbo))(?:-\d{4}-\d{2}-\d{2})?$/;
const geminiId =
  /^gemini-(\d+(?:\.\d+)?)-(pro|flash(?:-lite)?|carbon|hydrogen|neon)(?:-(preview|low|medium|high))?(?:-\d{2}-\d{2})?$/;

export function resolveClaudeAlias(value: string, ids: readonly string[]) {
  const [, key = "", context] = claudeAlias.exec(value) ?? [];
  const family = claudeFamilies.get(key);
  if (!family) return;
  const versions = ids.flatMap((id) => {
    const [, model, major, minor = "0", modelContext] = claudeId.exec(id) ?? [];
    if (model !== key || modelContext !== context) return [];
    return [{ id, version: `${major}.${minor}` }];
  });
  versions.sort(
    (a, b) =>
      b.version.localeCompare(a.version, "en", { numeric: true }) ||
      b.id.localeCompare(a.id),
  );
  const latest = versions[0];
  if (latest) return { id: latest.id, family };
}

function capitalize(word: string): string {
  return word.charAt(0).toUpperCase() + word.slice(1);
}

export function modelName(id: string): string {
  const claude = claudeId.exec(id);
  if (claude) {
    const [, key = "", major, minor, context] = claude;
    const family = claudeFamilies.get(key);
    if (!family) return id;
    const version = minor === undefined ? major : `${major}.${minor}`;
    return `Claude ${family} ${version}${context ? " (1M)" : ""}`;
  }

  const alias = claudeAlias.exec(id);
  if (alias) {
    const [, key = "", context] = alias;
    const family = key === "opusplan" ? "Opus Plan" : claudeFamilies.get(key);
    return `Claude ${family}${context ? " (1M)" : ""}`;
  }

  const gpt = gptId.exec(id);
  if (gpt) {
    const [, version, variant, codex, size] = gpt;
    const suffix = codex ? "-Codex" : variant ? ` ${capitalize(variant)}` : "";
    return `GPT-${version}${suffix}${size ? `-${capitalize(size)}` : ""}`;
  }

  const qwen = qwenId.exec(id);
  if (qwen) {
    const [, version, family, tier, standalone] = qwen;
    return [
      `Qwen${version}`,
      ...[family, tier, standalone].flatMap((word) =>
        word ? [capitalize(word)] : [],
      ),
    ].join("-");
  }

  const gemini = geminiId.exec(id);
  if (gemini) {
    const [, version, family = "", channel] = gemini;
    const product = family === "flash-lite" ? "Flash-Lite" : capitalize(family);
    const name = `Gemini ${version} ${product}`;
    if (!channel) return name;
    return channel === "preview"
      ? `${name} Preview`
      : `${name} (${capitalize(channel)})`;
  }

  return id;
}

export function modelIdAttributes(id: string | null | undefined) {
  return { title: id || undefined, "aria-description": id || undefined };
}
