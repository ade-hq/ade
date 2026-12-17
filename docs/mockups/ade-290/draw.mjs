import { writeFileSync } from "node:fs";

const localized = {
  en: {
    projects: "Projects",
    project: "Sample project",
    terminals: "Terminals",
    overview: "Overview",
    tasks: "Tasks",
    settings: "Settings",
    agent: "Agent 1",
    running: "Running",
    dialogue: "Dialogue",
    replace: "Replace agent",
    client: "Client",
    account: "Account",
    subscription: "Primary account",
    apiKey: "API account",
    claudeAccount: "Claude account",
    model: "Model",
    refresh: "Refresh",
    refreshing: "Refreshing…",
    asOf: "List as of",
    builtIn: "adehq list from Dec 17, 2026",
    offline: "Offline. Showing the saved list.",
    fallback: "Default",
    other: "Other model…",
    same: "Same price",
    less: "Half the price",
    rate: (amount) => `$${amount} / output token`,
    effort: "Effort",
    receives: "What the new agent receives",
    branch: "Branch",
    instructions: "Project instructions",
    noInstructions: "None",
    show: "Show",
    cancel: "Cancel",
    submit: "Replace",
    scenes: [
      "Current subscription list", "Stale list refreshing", "Offline list",
      "API-key pricing", "Built-in Claude subscription list", "Closed picker",
    ],
  },
  ru: {
    projects: "Проекты",
    project: "Пример проекта",
    terminals: "Терминалы",
    overview: "Обзор",
    tasks: "Задачи",
    settings: "Настройки",
    agent: "Агент 1",
    running: "Работает",
    dialogue: "Диалог",
    replace: "Заменить агента",
    client: "Клиент",
    account: "Аккаунт",
    subscription: "Основной аккаунт",
    apiKey: "Аккаунт с API-ключом",
    claudeAccount: "Аккаунт Claude",
    model: "Модель",
    refresh: "Обновить",
    refreshing: "Обновляем…",
    asOf: "Список на",
    builtIn: "Список adehq от 17.12.2026",
    offline: "Нет связи. Показан сохранённый список.",
    fallback: "По умолчанию",
    other: "Другая модель…",
    same: "Та же цена",
    less: "В 2 раза дешевле",
    rate: (amount) => `${amount.replace(".", ",")} $ / токен вывода`,
    effort: "Усилие",
    receives: "Что получит новый агент",
    branch: "Ветка",
    instructions: "Инструкции проекта",
    noInstructions: "Нет",
    show: "Показать",
    cancel: "Отмена",
    submit: "Заменить",
    scenes: [
      "Текущий список подписки", "Обновление устаревшего списка", "Список без сети",
      "Цена для API-ключа", "Встроенный список подписки Claude", "Закрытый список",
    ],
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
  accentText: "#b9a6ff",
  selected: "#373064",
  warning: "#f2b84b",
  running: "#4ad37f",
};

const height = 812;
const gap = 12;
const states = ["current", "refreshing", "offline", "api", "built-in", "closed"];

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
    box(x, y + 10, width, 40, colors.panel, open ? colors.focus : colors.border),
    label(x + 12, y + 35, value),
    chevron(x + width - 21, y + 30, open),
  ].join("");
}

function workspace(width, t, desktop, menuX) {
  const start = desktop ? 184 : 14;
  const mainWidth = width - start - 14;
  const rail = desktop
    ? [
        box(0, 0, 168, height, colors.panel, colors.border, 0),
        box(14, 15, 24, 24, colors.selected),
        label(20, 33, "A", 13, colors.text, 700),
        label(47, 33, "adehq", 16, colors.text, 650),
        label(16, 76, t.projects, 13, colors.muted, 600),
        box(10, 90, 148, 36, colors.popup),
        label(18, 113, t.project, 13),
        label(18, height - 23, t.settings, 13, colors.muted),
      ].join("")
    : "";
  const nav = desktop
    ? [[t.overview, 76], [t.tasks, 68], [t.terminals, 103]]
        .map(([name, span], i) => {
          const x = start + [0, 83, 158][i];
          return box(x, 13, span, 30, i === 2 ? "url(#accent)" : colors.popup, "none", 14)
            + label(x + 11, 33, name, 13);
        })
        .join("")
    : label(start, 33, t.project, 15, colors.text, 650);
  return [
    box(0, 0, width, height, colors.bg, "none", 0),
    rail,
    nav,
    box(start, 55, mainWidth, height - 70, colors.panel, colors.border),
    box(start + 11, 66, 96, 30, "url(#accent)", "none", 15),
    label(start + 24, 86, t.agent, 13, colors.text, 600),
    label(start + 121, 86, t.running, 13, colors.running),
    box(menuX - 94, 65, 86, 32, colors.panel, colors.border),
    label(menuX - 83, 86, t.dialogue, 13),
    box(start + 11, 108, mainWidth - 22, height - 136, colors.bg, colors.border),
    desktop ? box(start + 11, 108, Math.floor(mainWidth * 0.56), height - 136, colors.bg, colors.border) : "",
    box(menuX, 65, 36, 32, colors.popup, colors.focus),
    label(menuX + 10, 85, "⋯", 16, colors.text, 750),
  ].join("");
}

function handoverPreview(x, y, width, t) {
  return [
    box(x, y, width, 185, colors.bg, colors.border),
    label(x + 14, y + 24, t.receives, 14, colors.text, 650),
    label(x + 14, y + 55, t.branch, 12, colors.muted),
    label(x + 14, y + 74, "main", 13),
    label(x + 14, y + 104, t.instructions, 12, colors.muted),
    label(x + 14, y + 123, t.noInstructions, 13),
    box(x + 14, y + 138, 100, 32, colors.panel, colors.border),
    label(x + 25, y + 159, t.show, 13),
  ].join("");
}

function refreshFooter(x, y, t, state) {
  if (state === "built-in") return label(x, y, t.builtIn, 13, colors.muted);
  const refreshing = state === "refreshing";
  const time = state === "refreshing" || state === "offline" ? "15:18" : "15:37";
  const actionColor = refreshing ? colors.muted : colors.accentText;
  return [
    label(x, y, `${t.asOf} ${time} ·`, 13, colors.muted),
    `<path d="M${x + 134} ${y - 9} a5 5 0 1 0 2 5 m-2 -8 v4 h-4" fill="none" stroke="${actionColor}" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>`,
    label(x + 143, y, refreshing ? t.refreshing : t.refresh, 13, actionColor, 600),
    state === "offline" ? label(x, y + 22, t.offline, 12, colors.warning) : "",
  ].join("");
}

function menu(x, y, width, t, state) {
  const rows = state === "built-in"
    ? [[t.fallback, ""], ["Claude Opus 5.5", ""], ["Claude Sonnet 5.5", ""], ["Claude Haiku 4.5", ""], [t.other, ""]]
    : [
        [t.fallback, ""],
        ["GPT-6.3 Astra", ""],
        ["GPT-6.2 Sol", state === "api" ? t.rate("0.000015") : t.same],
        ["GPT-6.1 Terra", state === "api" ? t.rate("0.0000075") : t.less],
        [t.other, ""],
      ];
  let cursor = y + 5;
  const options = rows.map(([name, hint], index) => {
    const rowY = cursor;
    cursor += hint ? 44 : 32;
    return [
      index === 0 ? box(x + 5, rowY, width - 10, 32, colors.selected, "none", 6) : "",
      label(x + 12, rowY + 20, name),
      hint ? label(x + 12, rowY + 36, hint, 12, colors.muted) : "",
      index === 0 ? `<path d="M${x + width - 25} ${rowY + 15} l3 3 l6 -6" fill="none" stroke="${colors.accentText}" stroke-width="2"/>` : "",
    ].join("");
  }).join("");
  const bottom = cursor + 38 + (state === "offline" ? 21 : 0);
  return {
    bottom,
    drawing: [
      box(x, y, width, bottom - y, colors.popup, colors.border),
      options,
      `<path d="M${x + 1} ${cursor + 3} h${width - 2}" stroke="${colors.border}"/>`,
      refreshFooter(x + 12, cursor + 26, t, state),
    ].join(""),
  };
}

function screen(width, t, state, index) {
  const desktop = width > 390;
  const menuX = width - 61;
  const panelWidth = Math.min(832, width - 16);
  const panelX = width - 8 - panelWidth;
  const panelRight = panelX + panelWidth;
  const panelY = 111;
  const x = panelX + 16;
  const fieldWidth = desktop ? (panelWidth - 32 - 24) / 2 : panelWidth - 32;
  const open = state !== "closed";
  const client = state === "built-in" ? "Claude Code" : "Codex";
  const account = state === "built-in" ? t.claudeAccount : state === "api" ? t.apiKey : t.subscription;
  const modelMenu = open ? menu(x, 391, fieldWidth, t, state) : {
    bottom: 421,
    drawing: refreshFooter(x + 2, 412, t, state),
  };
  const effortY = modelMenu.bottom + 28;
  const actionsY = effortY + 65;
  return [
    `<g transform="translate(0 ${index * (height + gap)})" aria-label="${escape(t.scenes[index])}">`,
    workspace(width, t, desktop, menuX),
    box(panelX, panelY, panelWidth, actionsY + 54 - panelY, colors.popup, colors.border, 16),
    label(x, 144, t.replace, 17, colors.text, 650),
    label(panelRight - 30, 144, "×", 20, colors.muted),
    field(x, 181, fieldWidth, t.client, client),
    field(x, 259, fieldWidth, t.account, account),
    field(x, 337, fieldWidth, t.model, t.fallback, open),
    modelMenu.drawing,
    field(x, effortY, fieldWidth, t.effort, t.fallback),
    desktop ? handoverPreview(x + fieldWidth + 24, 157, fieldWidth, t) : "",
    box(panelRight - 210, actionsY, 87, 38, colors.panel, colors.border),
    label(panelRight - 195, actionsY + 24, t.cancel, 13),
    box(panelRight - 116, actionsY, 100, 38, "url(#accent)"),
    label(panelRight - 102, actionsY + 24, t.submit, 13, colors.text, 650),
    "</g>",
  ].join("\n");
}

for (const [locale, t] of Object.entries(localized)) {
  for (const width of [390, 1024, 1200, 1440]) {
    const sheetHeight = height * states.length + gap * (states.length - 1);
    const svg = [
      `<svg xmlns="http://www.w3.org/2000/svg" xml:lang="${locale}" width="${width}" height="${sheetHeight}" viewBox="0 0 ${width} ${sheetHeight}" font-family="DejaVu Sans, sans-serif" role="img">`,
      `<title>${escape(t.replace)} · ${width} px</title>`,
      `<desc>${escape(t.scenes.join(", "))}</desc>`,
      '<defs><linearGradient id="accent"><stop stop-color="#5a4cf0"/><stop offset="1" stop-color="#b02f93"/></linearGradient></defs>',
      box(0, 0, width, sheetHeight, colors.border, "none", 0),
      ...states.map((state, index) => screen(width, t, state, index)),
      "</svg>",
    ].join("\n");
    writeFileSync(new URL(`./${locale}-${width}.svg`, import.meta.url), svg + "\n");
  }
}
