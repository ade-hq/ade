// Demo costs of a standing role per model (ADE-10m): the share of an
// account's week a standing session takes, idle hours included, and its median
// spend over 7 days at API prices. Concept numbers like the rest of the demo
// data; measured spend replaces them once the app records it.
import type { StandingCost } from "../team/team-source";

export const demoStandingCosts: readonly StandingCost[] = [
  { client: "claude", model: "Opus 5.5", weekShare: 14, usd7d: 41 },
  { client: "claude", model: "Sonnet 5.5", weekShare: 8, usd7d: 18 },
  { client: "claude", model: "Haiku 5.5", weekShare: 3, usd7d: 6 },
  { client: "codex", model: "GPT-6.2", weekShare: 12, usd7d: 34 },
  { client: "codex", model: "GPT-6.2 mini", weekShare: 5, usd7d: 9 },
  { client: "antigravity", model: "Gemini Pro", weekShare: 10, usd7d: 22 },
  { client: "antigravity", model: "Gemini Flash", weekShare: 4, usd7d: 5 },
  { client: "qwen", model: "Qwen3 Coder", weekShare: 9, usd7d: 12 },
  { client: "qwen", model: "Qwen3 Coder Flash", weekShare: 4, usd7d: 4 },
];
