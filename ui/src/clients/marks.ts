// Which mark stands beside a client's name (core-ipc 14, ADE-23e). The owner's
// own icon, when the core found one in its icon folder, comes first. Without
// it the mark ADE ships: the vendor's own unmodified mark where the vendor's
// terms allow it (marks/SOURCES.md), otherwise a neutral mark drawn for ADE.
import { createSignal } from "solid-js";
import type {
  Common_ClientIcon,
  Common_ClientIconId,
} from "../ipc/wire.generated";
import type { ClientId } from "../team/team-source";
import cursorCube from "./marks/CUBE_2D_DARK.svg";
import githubInvertocat from "./marks/GitHub_Invertocat_White.svg";
import openAiBlossom from "./marks/OAI_OpenAI-Blossom_White.svg";

export type ClientIconId = Common_ClientIconId;

/** Vendor marks shipped unmodified: OpenAI for Codex, GitHub, Cursor. */
const vendorMarks: Partial<Record<ClientIconId, string>> = {
  codex: openAiBlossom,
  copilot_cli: githubInvertocat,
  cursor: cursorCube,
};

/** Neutral marks drawn for ADE: one letter, no vendor artwork. */
const neutralLetters: Partial<Record<ClientIconId, string>> = {
  claude_code: "C",
  qwen_code: "Q",
  antigravity: "A",
  gemini_cli: "G",
};

export type MarkSource =
  { kind: "image"; src: string } | { kind: "neutral"; letter: string };

export type LocalIcons = Partial<Record<ClientIconId, string>>;

/** The core's icons as `data:` URLs, which an img element shows. */
export function localIconUrls(icons: readonly Common_ClientIcon[]): LocalIcons {
  const urls: LocalIcons = {};
  for (const icon of icons)
    urls[icon.client] ??= `data:${icon.media_type};base64,${icon.data}`;
  return urls;
}

export function markSource(
  client: ClientIconId,
  local: LocalIcons,
): MarkSource {
  const src =
    local[client] ?? (client === "codex" ? undefined : vendorMarks[client]);
  if (src) return { kind: "image", src };
  return { kind: "neutral", letter: neutralLetters[client] ?? "?" };
}

/** The team views' client words (team-source.ts) in the core's terms. */
export const teamClientIcon: Record<ClientId, ClientIconId> = {
  claude: "claude_code",
  codex: "codex",
  qwen: "qwen_code",
  antigravity: "antigravity",
};

// One core per window: what it last served, empty until it answers.
const [localIcons, setLocalIcons] = createSignal<LocalIcons>({});
export { localIcons };

/** Replaces the icons with what the connected core serves. */
export function showLocalIcons(icons: readonly Common_ClientIcon[]): void {
  setLocalIcons(localIconUrls(icons));
}
