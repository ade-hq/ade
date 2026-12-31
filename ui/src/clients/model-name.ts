// Only recognize model families and suffixes that have a clear product name.
// A Claude alias identifies a family, since its version can vary by account.
const claudeFamilies = new Map([
  ["opus", "Opus"],
  ["sonnet", "Sonnet"],
  ["haiku", "Haiku"],
  ["fable", "Fable"],
]);

const claudeId = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?(\[1m\])?$/;
const claudeAlias = /^(?:claude-)?(opus|sonnet|haiku|fable|opusplan)(\[1m\])?$/;
const gptId =
  /^gpt-(\d+(?:\.\d+)?o?)(?:-(?:(astra|luna|sol|terra|mini|nano|pro)|(codex)(?:-(mini|max))?))?(?:-\d{4}-\d{2}-\d{2})?$/;
const qwenId =
  /^qwen(\d+(?:\.\d+)?)(?:-(coder)(?:-(plus|flash))?|-(plus|flash|max|turbo))(?:-\d{4}-\d{2}-\d{2})?$/;
const geminiId =
  /^gemini-(\d+(?:\.\d+)?)-(pro|flash(?:-lite)?|carbon|hydrogen|neon)(?:-(preview|low|medium|high|xhigh))?(?:-\d{2}-\d{2})?$/;

/** The named product family shared by versions and aliases of a known model. */
export function modelFamily(id: string): string | undefined {
  const claude = claudeId.exec(id) ?? claudeAlias.exec(id);
  const claudeFamily = claude?.[1];
  if (claudeFamily && claudeFamilies.has(claudeFamily))
    return `claude-${claudeFamily}`;
  const gpt = gptId.exec(id);
  if (gpt) return ["gpt", ...gpt.slice(2, 5).filter(Boolean)].join("-");
  const qwen = qwenId.exec(id);
  if (qwen) return ["qwen", ...qwen.slice(2, 5).filter(Boolean)].join("-");
  const gemini = geminiId.exec(id);
  if (gemini) return `gemini-${gemini[2]}`;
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
    if (channel === "xhigh") return `${name} (XHigh)`;
    return channel === "preview"
      ? `${name} Preview`
      : `${name} (${capitalize(channel)})`;
  }

  return id;
}

export function modelIdAttributes(id: string | null | undefined) {
  return { title: id || undefined, "aria-description": id || undefined };
}
