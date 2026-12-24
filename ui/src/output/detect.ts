export type OutputAction = {
  kind: "command" | "code" | "partial" | "text" | "link" | "path";
  value: string;
  start: number;
  end: number;
  label?: string;
};

export type OutputLink = {
  start: number;
  end: number;
  target: string;
};

export const shell =
  /^(?:sh|shell|bash|zsh|fish|ksh|dash|shell-session|bash-session|console|powershell|pwsh|ps1|cmd|bat)$/i;
const prompt = /^(?:[$%❯] |PS [^>\n]+> |[\w.-]+@[\w.-]+:[^\n]*?[$#] )\S/m;
const fence = /^ {0,3}(`{3,}|~{3,})([^\r\n]*)\r?$/gm;
const webStart = /^https?:\/\//i;
const control = /[\p{Cc}\p{Bidi_Control}]/u;

export function webTarget(value: string): URL | undefined {
  if (!webStart.test(value) || control.test(value) || /[\s\\]/u.test(value))
    return;
  const authority = value.slice(value.indexOf("//") + 2).split(/[/?#]/, 1)[0];
  if (!authority || authority.includes("@")) return;
  try {
    const url = new URL(value);
    if (!url.username && !url.password) return url;
  } catch {
    // The text is still available for copying.
  }
}

export function onHost(url: URL): boolean {
  const host = url.hostname.replace(/\.$/, "");
  return (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    /^127(?:\.\d+){3}$/.test(host) ||
    host === "0.0.0.0" ||
    /^\[(?:::|::1|::ffff:7f[0-9a-f]{2}:[0-9a-f]+)\]$/.test(host)
  );
}

export function trimUrl(value: string): string {
  let parentheses = 0;
  let brackets = 0;
  let end = value.length;
  for (const char of value) {
    if (char === "(") parentheses++;
    if (char === ")") parentheses--;
    if (char === "[") brackets++;
    if (char === "]") brackets--;
  }
  while (end > 0) {
    const last = value.charAt(end - 1);
    if (last === ")" && parentheses < 0) parentheses++;
    else if (last === "]" && brackets < 0) brackets++;
    else if (!/[.,;!?]/.test(last)) break;
    end--;
  }
  return value.slice(0, end);
}

/** The place after a path: `:42`, `:42:7`, or the lines `:42-50`. */
const place = /:(\d+)(?:-\d+|:(\d+))?$/;
/** A compiler or grep goes on after the place: `src/app.ts:42:7: error`. */
const placeInside = /^(.*?[^:]:\d+(?:-\d+|:\d+(?![^:]))?)(?::(?!\d+$)|$)/;

export type FilePlace = { line: number; column?: number };

/** A path as it was printed, and the place in the file. Both count from 1. */
export function splitPlace(value: string): { path: string; place?: FilePlace } {
  const found = place.exec(value);
  if (value) return { path: `${value}!` };
  if (!found) return { path: value };
  const path = value.slice(0, found.index);
  const [line, column] = found.slice(1).map((digits) => {
    const number = Number(digits);
    // An editor is told the place in 32 bits, and no file has a line 0.
    return number > 0 && number < 2 ** 32 ? number : undefined;
  });
  return line ? { path, place: { line, column } } : { path };
}

const rootedPath = /^(?:[a-z]:[\\/]|(?:~|\.\.?)[\\/]|[\\/]{1,2})[^\\/]/i;
const fileLocation = /^[\w.-]+\.[\w-]+:\d+(?:[-:]\d+)?$/;
const markdownLink =
  /\[([^\]\r\n]+)\]\((https?:\/\/(?:[^\s<>"`()]|\([^\s<>"`()]*\))+)\)/;
const bareLink = /https?:\/\/[^\s<>"'`]+/;
const terminalText =
  /(?:`[^`\r\n]+`|"[^"\r\n]+"|'[^'\r\n]+')(?::\d+){0,2}|[^\s<>"'`()[\]{},;=|]+/;
const tokens = new RegExp(
  `${markdownLink.source}|${bareLink.source}|${terminalText.source}`,
  "giu",
);

function explicitPath(value: string): boolean {
  if (rootedPath.test(value) || fileLocation.test(value)) return true;
  const parts = value.replace(place, "").split(/[\\/]/);
  if (parts.length < 2 || parts.some((part) => !part || /^\d+$/.test(part)))
    return false;
  // A single slash occurs in prose. Ask for another path segment or a filename.
  const extension = /\.([\p{L}\p{N}_-]+)$/u.exec(parts.at(-1) ?? "")?.[1];
  return parts.length > 2 || /\p{L}/u.test(extension ?? "");
}

export function detectOutput(
  source: string,
  options: {
    terminal?: boolean;
    truncated?: boolean;
    links?: OutputLink[];
    /** False looks for paths in a prompt's line too, not only the whole line. */
    prompts?: boolean;
  } = {},
): OutputAction[] {
  const actions: OutputAction[] = [];
  const links = options.links ?? [];
  for (const { start, end, target } of links) {
    const label = source.slice(start, end);
    if (label.trim())
      actions.push({ kind: "link", value: target, label, start, end });
  }

  function prose(start: number, end: number) {
    const slice = source.slice(start, end);
    const covered = (from: number, to: number) =>
      links.some((link) => from < link.end && to > link.start);
    const prompts: { start: number; end: number }[] = [];
    for (const match of options.prompts === false
      ? []
      : slice.matchAll(new RegExp(prompt, "gm"))) {
      const from = start + match.index;
      const newline = source.indexOf("\n", from);
      const to = newline < 0 ? end : Math.min(newline, end);
      actions.push({
        kind: "text",
        value: source.slice(from, to).replace(/\r$/, ""),
        start: from,
        end: to,
      });
      prompts.push({ start: from, end: to });
    }

    for (const match of slice.matchAll(tokens)) {
      const from = start + match.index;
      const to = from + match[0].length;
      if (covered(from, to)) continue;
      const [token, label, destination] = match;
      if (destination || webStart.test(token)) {
        const value = destination ?? trimUrl(token);
        if (value)
          actions.push({ kind: "link", value, label, start: from, end: to });
        continue;
      }
      if (prompts.some((span) => span.start <= from && to <= span.end))
        continue;
      // A trailing location can also sit outside the quotes/backticks.
      const quoted = /^([`"'])(.+?)\1((?::\d+){0,2})$/.exec(token);
      const value = quoted
        ? (quoted[2] ?? "") + (quoted[3] ?? "")
        : (placeInside.exec(token)?.[1] ?? token.replace(/[.,;!?]$/, ""));
      if (quoted && webStart.test(value))
        actions.push({ kind: "link", value, start: from, end: to });
      else if (explicitPath(value) && !control.test(value))
        actions.push({ kind: "path", value, start: from, end: to });
    }
  }

  let after = 0;
  let opening:
    | { char: string; size: number; label: string; body: number; start: number }
    | undefined;
  for (const match of source.matchAll(fence)) {
    const [line, marker = "", info = ""] = match;
    const lineEnd = match.index + line.length;
    if (opening) {
      if (
        marker.charAt(0) !== opening.char ||
        marker.length < opening.size ||
        info.trim()
      )
        continue;
      const value = source
        .slice(opening.body, match.index)
        .replace(/\r?\n$/, "");
      const kind = options.terminal
        ? "text"
        : shell.test(opening.label)
          ? "command"
          : "code";
      if (value.trim())
        actions.push({
          kind,
          value,
          label: opening.label,
          start: opening.start,
          end: lineEnd,
        });
      opening = undefined;
      after = lineEnd + 1;
    } else if (marker.charAt(0) !== "`" || !info.includes("`")) {
      prose(after, match.index);
      opening = {
        char: marker.charAt(0),
        size: marker.length,
        label: info.trim().split(/\s+/, 1)[0] ?? "",
        body: lineEnd + 1,
        start: match.index,
      };
    }
  }
  if (opening) {
    const value = source.slice(opening.body);
    if (value.trim())
      actions.push({
        kind: "partial",
        value,
        label: opening.label,
        start: opening.start,
        end: source.length,
      });
  } else {
    // A cut at the end of a record may have cut a URL, path or prompt in half.
    const end = options.truncated
      ? source.lastIndexOf("\n") + 1
      : source.length;
    if (end > after) prose(after, end);
  }
  return actions.sort((a, b) => a.start - b.start);
}
