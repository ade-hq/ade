// The name a person reads for a model id, in the model picker and on an
// approval card: `claude-opus-5-5` reads «Claude Opus 5.5». Only ids in
// Anthropic's own scheme, a known family and a version, are named; any other
// id, a dated one included, shows as it is.

const claudeFamilies: Readonly<Record<string, string>> = {
  opus: "Opus",
  sonnet: "Sonnet",
  haiku: "Haiku",
  fable: "Fable",
};

const claudeId = /^claude-([a-z]+)-(\d+)(?:-(\d))?$/;

export function modelName(id: string): string {
  const found = claudeId.exec(id);
  const family = found?.[1] && claudeFamilies[found[1]];
  if (!found || !family) return id;
  const [, , major, minor] = found;
  return `Claude ${family} ${minor === undefined ? major : `${major}.${minor}`}`;
}
