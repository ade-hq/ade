import { writeFileSync } from "node:fs";

const copy = {
  en: {
    projects: "Projects",
    home: "Overview",
    tasks: "Tasks",
    terminals: "Terminals",
    settings: "Settings",
    heading: "Replace agent",
    client: "Client",
    account: "Account",
    model: "Model",
    refresh: "Refresh",
    asOf: "List as of",
    stale: "List may be out of date.",
    offline: "Offline. Showing the saved list.",
    fallback: "Default",
    other: "Other model…",
    unknown: "Price unknown",
    known: "$15 / 1M output tokens",
    effort: "Effort",
    context: "What the new agent receives",
    branch: "Branch",
    work: "Project instructions",
    sample: "Sample project",
    tab: "Agent 1",
    states: ["Current list", "Stale list", "Offline list"],
  },
  ru: {
    projects: "Проекты",
    home: "Обзор",
    tasks: "Задачи",
    terminals: "Терминалы",
    settings: "Настройки",
    heading: "Заменить агента",
    client: "Клиент",
    account: "Аккаунт",
    model: "Модель",
    refresh: "Обновить",
    asOf: "Список на",
    stale: "Список мог устареть.",
    offline: "Нет связи. Показан сохранённый список.",
    fallback: "По умолчанию",
    other: "Другая модель…",
    unknown: "Цена неизвестна",
    known: "15 $ / 1 млн токенов вывода",
    effort: "Усилие",
    context: "Что получит новый агент",
    branch: "Ветка",
    work: "Инструкции проекта",
    sample: "Пример проекта",
    tab: "Агент 1",
    states: ["Текущий список", "Устаревший список", "Список без сети"],
  },
};

const colors = {
  bg: "#0f0f12",
  panel: "#1b1b20",
  popup: "#27272d",
  border: "#2e2e35",
  text: "#f1f1f3",
  muted: "#b4b4be",
  focus: "#8f72ff",
  selected: "#373064",
  warning: "#f2b84b",
};

const escape = (value) =>
  value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
const box = (x, y, w, h, fill, stroke = "none", r = 10) =>
  `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${fill}" stroke="${stroke}"/>`;
const label = (x, y, value, size = 14, color = colors.text, weight = 400) =>
  `<text x="${x}" y="${y}" fill="${color}" font-size="${size}" font-weight="${weight}">${escape(value)}</text>`;
const chevron = (x, y, open) =>
  `<path d="M${x - 4} ${y + (open ? 2 : -2)} l4 ${open ? -4 : 4} l4 ${open ? 4 : -4}" fill="none" stroke="${colors.muted}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>`;

function field(x, y, width, name, value, open = false) {
  return [
    label(x, y, name, 13, colors.muted, 600),
    box(x, y + 9, width, 42, open ? colors.popup : colors.panel, open ? colors.focus : colors.border),
    label(x + 12, y + 35, value),
    chevron(x + width - 21, y + 30, open),
  ].join("");
}

const height = 696;

function screen(width, t, state, index) {
  const desktop = width > 390;
  const rail = desktop ? 168 : 0;
  const x = rail + (desktop ? 36 : 22);
  const right = width - (desktop ? 38 : 22);
  const formWidth = desktop ? Math.min(476, right - x - 286) : right - x;
  const selectY = 322;
  const popupY = selectY + 55;
  const refreshWidth = 104;
  const refreshX = x + formWidth - refreshWidth;
  const now = ["15:37", "15:18", "15:18"][index];
  const rows = [
    [t.fallback, ""],
    ["GPT-6.3 Astra", t.unknown],
    ["GPT-6.2 Sol", t.known],
    [t.other, ""],
  ];
  const popup = rows.map(([name, hint], i) => {
    const rowY = popupY + [5, 40, 88, 136][i];
    return [
      i === 0 ? box(x + 5, rowY, formWidth - 10, 34, colors.selected, "none", 6) : "",
      label(x + 13, rowY + 22, name, 14),
      hint ? label(x + 13, rowY + 39, hint, 12, colors.muted) : "",
      i === 0 ? `<path d="M${x + formWidth - 25} ${rowY + 17} l3 3 l6 -6" fill="none" stroke="${colors.focus}" stroke-width="2"/>` : "",
    ].join("");
  }).join("");
  const railUi = desktop
    ? [
        box(0, 0, rail, height, colors.panel, colors.border, 0),
        box(15, 16, 23, 23, colors.selected, "none", 6),
        label(20, 33, "A", 13, colors.text, 700),
        label(46, 33, "adehq", 16, colors.text, 650),
        label(16, 76, t.projects, 13, colors.muted, 600),
        box(10, 91, rail - 20, 36, colors.popup),
        label(18, 114, t.sample, 13),
        label(18, height - 22, t.settings, 13, colors.muted),
      ].join("")
    : "";
  const nav = desktop
    ? [t.home, t.tasks, t.terminals, t.settings]
        .map((item, i) => {
          const left = x + [0, 84, 160, 271][i];
          return box(left, 12, [76, 68, 103, 103][i], 30, i === 2 ? colors.selected : colors.popup, "none", 15)
            + label(left + 12, 32, item, 13);
        })
        .join("")
    : label(x, 32, t.sample, 15, colors.text, 600);
  return [
    `<g transform="translate(0 ${index * (height + 12)})" aria-label="${escape(t.states[index])}">`,
    box(0, 0, width, height, colors.bg, "none", 0),
    railUi,
    nav,
    box(x - 9, 59, right - x + 18, height - 75, colors.panel, colors.border),
    box(x, 72, 96, 28, colors.selected, "none", 14),
    label(x + 14, 91, t.tab, 13, colors.text, 600),
    label(x, 136, t.heading, 17, colors.text, 650),
    label(right - 12, 135, "×", 18, colors.muted),
    field(x, 173, formWidth, t.client, "Codex"),
    field(x, 235, formWidth, t.account, "Codex 1"),
    field(x, selectY, formWidth, t.model, t.fallback, true),
    box(refreshX, 294, refreshWidth, 32, colors.popup, colors.border, 8),
    label(refreshX + 11, 315, t.refresh, 13, colors.text, 600),
    box(x, popupY, formWidth, 175, colors.popup, colors.border),
    popup,
    label(x, 578, `${t.asOf} ${now}`, 13, colors.muted),
    index ? label(x, 599, state, 13, colors.warning) : "",
    field(x, 624, formWidth, t.effort, t.fallback),
    desktop ? [
      box(x + formWidth + 20, 156, 264, 167, colors.bg, colors.border),
      label(x + formWidth + 34, 181, t.context, 14, colors.text, 600),
      label(x + formWidth + 34, 222, t.branch, 13, colors.muted),
      label(x + formWidth + 34, 244, "main", 14),
      label(x + formWidth + 34, 282, t.work, 13, colors.muted),
    ].join("") : "",
    "</g>",
  ].join("\n");
}

for (const [locale, t] of Object.entries(copy)) {
  for (const width of [390, 1024, 1200, 1440]) {
    const svg = [
      `<svg xmlns="http://www.w3.org/2000/svg" xml:lang="${locale}" width="${width}" height="${height * 3 + 24}" viewBox="0 0 ${width} ${height * 3 + 24}" font-family="DejaVu Sans, sans-serif" role="img">`,
      `<title>${escape(t.heading)} · ${width} px</title>`,
      `<desc>${escape(t.states.join(", "))}</desc>`,
      box(0, 0, width, height * 3 + 24, colors.border, "none", 0),
      ...["", t.stale, t.offline].map((state, index) => screen(width, t, state, index)),
      "</svg>",
    ].join("\n");
    writeFileSync(new URL(`./${locale}-${width}.svg`, import.meta.url), svg + "\n");
  }
}
