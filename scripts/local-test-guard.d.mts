export function fileArguments(
  kind: "vitest" | "playwright",
  args: readonly string[],
): string[];

export function guardLocalTests(
  kind: "vitest" | "playwright",
  args?: readonly string[],
  env?: NodeJS.ProcessEnv,
): void;
