// ADE-280: the rendering sample. The same bytes go to ADE's terminal (the demo
// terminal, research-terminal-render.spec.ts) and to a native terminal on the
// CI runner, so the shots compare one screen. It holds what agent TUIs draw: a
// Codex-like frame and input box, the symbols Claude Code and Codex use, box
// drawing and blocks, powerline and Nerd Font icons, the 16 ANSI colours, text
// styles and a long `ls -l`. Earlier output above it gives the scrollbar work.

const csi = "\x1b[";
const sgr = (codes: string, text: string) => `${csi}${codes}m${text}${csi}0m`;
const bold = (text: string) => sgr("1", text);
const dim = (text: string) => sgr("2", text);

/** Columns a line takes: escape sequences take none, each code point one. */
const sequence = new RegExp(`${csi.replace("[", "\\[")}[0-9;:]*[A-Za-z]`, "g");
export const columns = (line: string) => [...line.replace(sequence, "")].length;

/** Width of the frames, in columns; no line of the sample is over 96. */
const frame = 52;
const boxed = (inner: string) =>
  `${dim("│")} ${inner}${" ".repeat(frame - 4 - columns(inner))} ${dim("│")}`;

const earlier = Array.from(
  { length: 40 },
  (_, index) =>
    `   ${sgr("1;32", "Compiling")} ade-crate-${String(index + 1).padStart(2, "0")} v0.1.0 (/work/crates/ade-crate-${index + 1})`,
);

const colours = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
];

const header = [
  dim(`╭${"─".repeat(frame - 2)}╮`),
  boxed(`${dim(">_")} ${bold("OpenAI Codex")} ${dim("(v0.178.0)")}`),
  boxed(
    `${dim("model:")}       gpt-6.2 high   ${sgr("36", "/model")} ${dim("to change")}`,
  ),
  boxed(`${dim("directory:")}   ~/project/ade`),
  boxed(`${dim("permissions:")} ${sgr("35", "YOLO mode")}`),
  dim(`╰${"─".repeat(frame - 2)}╯`),
];

const agent = [
  // Sequences JetBrains Mono would join into ligatures (`=>`, `===`, `!=`).
  `${sgr("1;36", "›")} Why does (a, b) => a === b fail when x != y?`,
  `${sgr("32", "•")} ${bold("Ran")} git status --short`,
  `  ${dim("└")} M ui/src/terminal/view.tsx`,
  `${sgr("36", "⠋")} ${bold("Working")} ${dim("(12s • esc to interrupt)")}  ${dim("⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏")}`,
  `${sgr("32", "⏺")} ${bold("Read")}(ui/src/terminal/view.tsx)`,
  `  ${dim("⎿")}  Read 695 lines ${dim("(ctrl+o to expand)")}`,
  `${sgr("35", "✻")} Thinking…  ${sgr("32", "✔")} passed  ${sgr("31", "✘")} failed  ${dim("↳")} follow-up  ★ ☐ ☑ ☒ ◐ ◓ ◑ ◒  ${sgr("35", "⏵⏵")} accept edits on ${dim("⏸")}`,
];

const boxes = [
  `┌──────┬──────┐  ╔══════╦══════╗  ┏━━━━━━┳━━━━━━┓  ▁▂▃▄▅▆▇█  ░░▒▒▓▓██`,
  `│ cell │ cell │  ║ dbl  ║ dbl  ║  ┃ bold ┃ bold ┃  ▏▎▍▌▋▊▉█  ▖▗▘▙▚▛▜▝▞▟`,
  `└──────┴──────┘  ╚══════╩══════╝  ┗━━━━━━┻━━━━━━┛  ╭─╮╰─╯╱╲╳  ⣿⡇⠿⠶⣀`,
];

// Powerline separators (U+E0B0, U+E0B1, U+E0B4, U+E0A0) and Nerd Font icons
// (folder U+F07B, Node U+E718, branch U+F418, Rust U+E7A8, Linux U+F17C).
const powerline =
  `${sgr("30;44", " \uf07b ~/project/ade ")}${sgr("34;42", "\ue0b0")}` +
  `${sgr("30;42", " \ue0a0 main ")}${sgr("32;43", "\ue0b0")}` +
  `${sgr("30;43", " +2 ~1 ")}${sgr("33", "\ue0b0")} ${dim("\ue0b1")}  ` +
  `${sgr("32", "\ue718")} node  ${sgr("35", "\uf418")} 4  ${sgr("31", "\ue7a8")} 1.92  \uf17c ${sgr("36", "\ue0b4")}`;

const palette = [
  colours.map((name, index) => sgr(`3${index}`, name)).join(" "),
  colours.map((name, index) => sgr(`9${index}`, name)).join(" "),
  colours.map((_, index) => sgr(`4${index}`, "   ")).join("") +
    "  " +
    colours.map((_, index) => sgr(`10${index}`, "   ")).join("") +
    "  " +
    Array.from({ length: 24 }, (_, index) => {
      const shade = Math.round((index / 23) * 255);
      return `${csi}48;2;${shade};${96 + Math.round(shade / 3)};${255 - shade}m `;
    }).join("") +
    `${csi}0m`,
  [
    bold("bold"),
    dim("dim"),
    sgr("3", "italic"),
    sgr("4", "underline"),
    sgr("4:3", "curly"),
    sgr("9", "strike"),
    sgr("7", "inverse"),
    sgr("1;35", "bold magenta"),
    sgr("2;35", "dim magenta"),
    sgr("38;5;141", "violet 141"),
  ].join("  "),
];

const listing = [
  `${sgr("32", "$")} ls -l --color=always`,
  `drwxr-xr-x  12 dev dev     4096 Dec 17 02:48 ${sgr("1;34", "crates")}`,
  `-rwxr-xr-x   1 dev dev     2203 Dec 17 02:48 ${sgr("1;32", "build.sh")}`,
  `lrwxrwxrwx   1 dev dev       14 Dec 17 02:48 ${sgr("1;36", "latest")} -> target/release`,
  `drwxr-xr-x 238 dev dev    12288 Dec 17 02:48 ${sgr("1;34", "node_modules")}`,
  `-rw-r--r--   1 dev dev 92164000 Dec 17 02:48 jetbrains-mono-regular-with-a-long-file-name.woff2`,
];

const input = [
  dim("─".repeat(frame + 28)),
  `${bold("›")} ${dim("Ask Codex to do anything")}`,
  dim("─".repeat(frame + 28)),
  `  ${sgr("33", "gpt-6.2 high")} ${dim("·")} ${sgr("32", "~/project/ade")}${" ".repeat(32)}${sgr("33", "⚠ 1 warning")} ${dim("·")} ${bold("f2")} to view`,
];

/** The screen the shots compare, top to bottom. */
export const sampleLines = [
  ...header,
  ...agent,
  ...boxes,
  powerline,
  ...palette,
  ...listing,
  ...input,
];

/** The whole sample, lines joined with CR LF, the cursor after the input box's prompt. */
export const renderSample =
  [...earlier, ...sampleLines].join("\r\n") +
  // Back to the prompt line of the input box, after its two-column marker.
  `${csi}2A${csi}3G`;
