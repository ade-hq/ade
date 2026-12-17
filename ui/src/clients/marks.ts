// Which mark stands beside a client's name (core-ipc 14, ADE-23e). The owner's
// own icon, when the core found one in its icon folder, comes first. Without
// it the mark ADE ships: the vendor's own unmodified mark where the vendor's
// terms allow it (marks/SOURCES.md), otherwise a neutral mark drawn for ADE.
// An image that fails to load gives way to the next of these.
import { createSignal } from "solid-js";
import type {
  Common_ClientIcon,
  Common_ClientIconId,
} from "../ipc/wire.generated";
import type { ThemeId } from "../shell/themes";
import type { ClientId } from "../team/team-source";
import openAiBlossomBlack from "./marks/OAI_OpenAI-Blossom_Black.svg";
import openAiBlossom from "./marks/OAI_OpenAI-Blossom_White.svg";

export type ClientIconId = Common_ClientIconId;

/**
 * Vendor marks shipped unmodified, only for a client ADE starts: OpenAI's for
 * Codex. GitHub's and Cursor's come with the clients (marks/SOURCES.md). Each
 * theme takes the vendor's own file for it, never a recoloured copy: the
 * white mark on the dark theme, the black one on the light theme (ADE-204).
 */
const vendorMarks: Record<ThemeId, Partial<Record<ClientIconId, string>>> = {
  dark: { codex: openAiBlossom },
  light: { codex: openAiBlossomBlack },
};

/**
 * Neutral marks drawn for ADE: one letter, no vendor artwork. The name's first
 * letter, or its next letter where an earlier client took it. Codex shows its
 * letter only if the shipped mark failed to load.
 */
const neutralLetters: Record<ClientIconId, string> = {
  claude_code: "C",
  codex: "O",
  qwen_code: "Q",
  antigravity: "A",
  gemini_cli: "G",
  copilot_cli: "P",
  cursor: "U",
  open_code2: "O",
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

/**
 * The owner's icon, else the vendor mark for the theme, else the letter;
 * `failed` are skipped.
 */
export function markSource(
  client: ClientIconId,
  local: LocalIcons,
  failed: ReadonlySet<string> = new Set(),
  theme: ThemeId = "dark",
): MarkSource {
  const src = [
    local[client],
    vendorMarks[theme === "light" ? "dark" : theme][client],
  ].find((url) => url !== undefined && !failed.has(url));
  if (src) return { kind: "image", src };
  return { kind: "neutral", letter: neutralLetters[client] };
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

// Image URLs that failed to load in this window, a damaged icon file say.
const [failedImages, setFailedImages] = createSignal<ReadonlySet<string>>(
  new Set(),
);
export { failedImages };

/** Shows the next mark wherever `src` stood. */
export function imageFailed(src: string): void {
  if (!failedImages().has(src))
    setFailedImages((failed) => new Set([...failed, src]));
}

/** Replaces the icons with what the connected core serves. */
export function showLocalIcons(icons: readonly Common_ClientIcon[]): void {
  setLocalIcons(localIconUrls(icons));
}
