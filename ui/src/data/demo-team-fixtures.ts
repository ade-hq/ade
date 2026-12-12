// Demo and worst-case team data for the demo team source (card T). Keys are the
// project keys of demo-fixtures.ts per dataset; task branches match the demo
// worktrees there. Every value is what a real team could produce.
import type {
  Account,
  Agent,
  AgentState,
  CheckItem,
  CheckStatus,
  Checks,
  ClientId,
  Handoff,
  Merge,
  Task,
  TaskStep,
  Team,
  TerminalLine,
} from "../team/team-source";
import type { DemoDataset } from "./demo-fixtures";
import {
  granitNames,
  granitQuestions,
  granitTasks,
  syncTeam,
} from "./demo-task-fixtures";

const root = "/home/user/project";

type AgentSpec = Pick<
  Agent,
  | "id"
  | "name"
  | "role"
  | "client"
  | "model"
  | "account"
  | "state"
  | "activity"
  | "cwd"
> &
  Partial<Agent>;

function agent(spec: AgentSpec): Agent {
  return {
    stateMinutes: null,
    limitReset: null,
    taskId: null,
    terminal: [],
    dialogue: [],
    ...spec,
  };
}

type TaskSpec = Pick<
  Task,
  "id" | "title" | "step" | "status" | "holder" | "updatedMinutes"
> &
  Partial<Task>;

function task(spec: TaskSpec): Task {
  return {
    branch: null,
    handoffs: [],
    messages: [],
    review: null,
    checks: null,
    merge: { status: "not_ready", note: null, commit: null },
    ...spec,
  };
}

const line = {
  cmd: (text: string): TerminalLine => ({ kind: "cmd", text }),
  out: (text: string): TerminalLine => ({ kind: "out", text }),
  ok: (text: string): TerminalLine => ({ kind: "ok", text }),
  warn: (text: string): TerminalLine => ({ kind: "warn", text }),
  err: (text: string): TerminalLine => ({ kind: "err", text }),
  dim: (text: string): TerminalLine => ({ kind: "dim", text }),
  agent: (text: string): TerminalLine => ({ kind: "agent", text }),
};

const gateItems = [
  "format",
  "lint",
  "types",
  "unit",
  "e2e",
  "secrets",
] as const;
type GateItem = (typeof gateItems)[number];

const passedDetail: Record<GateItem, string> = {
  format: "Prettier, rustfmt",
  lint: "0 ошибок",
  types: "0 ошибок",
  unit: "212 тестов",
  e2e: "Chromium и WebKit, 390 и 1440 px",
  secrets: "утечек нет",
};

/** A gate run: every item passed unless listed. */
function gate(
  run: string,
  head: string,
  changed: Partial<Record<GateItem, [CheckStatus, string]>> = {},
): Checks {
  const items: CheckItem[] = gateItems.map((name) => {
    const [status, detail] = changed[name] ?? ["passed", passedDetail[name]];
    return { name, status, detail };
  });
  const status: CheckStatus = items.some((item) => item.status === "failed")
    ? "failed"
    : items.some((item) => item.status === "running")
      ? "running"
      : items.some((item) => item.status === "queued")
        ? "queued"
        : "passed";
  return { run, head, status, items };
}

const models: Record<ClientId, string[]> = {
  claude: ["Opus 5.5", "Sonnet 5.5", "Haiku 5.5"],
  codex: ["GPT-6.2", "GPT-6.2 mini"],
  antigravity: ["Gemini Pro", "Gemini Flash"],
  qwen: ["Qwen3 Coder", "Qwen3 Coder Flash"],
};

function notReady(note: string): Merge {
  return { status: "not_ready", note, commit: null };
}

// ---------------------------------------------------------------- Лотос (demo)

const lotosWorktrees = `${root}/.worktrees/lotos`;

const lotosAgents: Agent[] = [
  agent({
    id: "pm",
    name: "ПМ",
    role: "pm",
    client: "claude",
    model: "Opus 5.5",
    account: "claude-1",
    state: "working",
    activity: "Говорит с вами",
    cwd: `${root}/lotos`,
    terminal: [
      line.agent("● Читаю доску задач"),
      line.dim("  6 задач: 1 ждёт вас, 1 на ревью, 2 у воркеров, 1 влита"),
      line.agent("● Пишу план для F-418 «Тёмная тема»"),
      line.out(
        "  Цель: тёмная тема на всех экранах, переключатель в настройках",
      ),
      line.out("  По умолчанию: как в системе"),
      line.out("  Риски: контраст графиков, письма с белым фоном"),
      line.agent("● Отправил вам план на одобрение"),
      line.dim("  жду ответа"),
    ],
    dialogue: [
      {
        at: "09:40",
        from: "owner",
        to: "pm",
        text: "Что сейчас с оплатой картой?",
      },
      {
        at: "09:41",
        from: "pm",
        to: "owner",
        text: "F-412 у Воркера 1: форма карты готова, осталась проверка 3-D Secure. Ревью после обеда. F-409 «Вход по почте» уже на ревью.",
      },
      {
        at: "09:52",
        from: "owner",
        to: "pm",
        text: "Тёмную тему тоже хочу, но без спешки",
      },
      {
        at: "09:58",
        from: "pm",
        to: "owner",
        text: "Записал F-418. План: тёмная тема на всех экранах, переключатель в настройках, по умолчанию как в системе. Около двух дней работы. Одобрите?",
      },
    ],
  }),
  agent({
    id: "lead",
    name: "Лид",
    role: "lead",
    client: "claude",
    model: "Opus 5.5",
    account: "claude-1",
    state: "working",
    activity: "Раздаёт задачи",
    taskId: "F-416",
    cwd: `${root}/lotos`,
    terminal: [
      line.agent("● Беру F-416 «Округление суммы в корзине» из очереди"),
      line.cmd(
        "git worktree add ../.worktrees/lotos/f-416-cart-rounding -b lotos/f-416-cart-rounding",
      ),
      line.out("Preparing worktree (new branch 'lotos/f-416-cart-rounding')"),
      line.out(
        "HEAD is now at 3f2a91c F-405: push-уведомления о статусе заказа",
      ),
      line.agent("● Пишу бриф для Воркера 3"),
      line.out("  Акцепт: сумма в корзине округляется до копеек, как в чеке"),
      line.agent("● Ревью F-412 отдам Ревьюеру 2, когда Воркер 1 закончит"),
    ],
    dialogue: [
      {
        at: "09:10",
        from: "pm",
        to: "lead",
        text: "F-416 одобрен владельцем: в корзине видно 99,999 ₽. Бери в работу.",
      },
      {
        at: "09:12",
        from: "lead",
        to: "pm",
        text: "Беру. Отдам Воркеру 3, он свободен.",
      },
    ],
  }),
  agent({
    id: "w1",
    name: "Воркер 1",
    role: "worker",
    client: "codex",
    model: "GPT-6.2",
    account: "codex-1",
    state: "working",
    activity: "Экран оплаты картой",
    taskId: "F-412",
    cwd: `${lotosWorktrees}/f-412-payment-screen`,
    terminal: [
      line.agent("● Читаю задачу F-412 и бриф лида"),
      line.cmd("git status --short"),
      line.out(" M src/payment/CardForm.tsx"),
      line.out(" M src/payment/validateCard.ts"),
      line.agent("● Проверка срока карты: месяц 01–12, год не в прошлом"),
      line.dim("  src/payment/validateCard.ts  +18 −4"),
      line.cmd("bun run lint"),
      line.ok("Found 0 warnings and 0 errors."),
      line.cmd("bun test src/payment"),
      line.ok(" 14 pass"),
      line.out(" 0 fail"),
      line.agent(
        "● Подключаю 3-D Secure: редирект банка и возврат на экран оплаты",
      ),
      line.dim("  src/payment/threeDs.ts  +42"),
      line.warn(
        "  ! В песочнице банка нет тестовой карты с 3-D Secure 2.2, спросил лида",
      ),
      line.agent("● Пишу тест на отказ банка"),
    ],
    dialogue: [
      {
        at: "10:05",
        from: "lead",
        to: "w1",
        text: "Бриф F-412: экран оплаты картой. Номер, срок, CVC, 3-D Secure через редирект банка. Акцепт в задаче, ветка `lotos/f-412-payment-screen`. Вопросы мне.",
      },
      {
        at: "10:07",
        from: "w1",
        to: "lead",
        text: "Принял. Начинаю с формы и проверки срока.",
      },
      {
        at: "11:20",
        from: "w1",
        to: "lead",
        text: "В песочнице банка нет тестовой карты с 3-D Secure 2.2. Проверить на 2.1?",
      },
      {
        at: "11:24",
        from: "lead",
        to: "w1",
        text: "Да, на 2.1. Для 2.2 заведу отдельную задачу.",
      },
    ],
  }),
  agent({
    id: "w2",
    name: "Воркер 2",
    role: "worker",
    client: "codex",
    model: "GPT-6.2",
    account: "codex-1",
    state: "working",
    activity: "Правит замечания ревью",
    taskId: "F-415",
    cwd: `${lotosWorktrees}/f-415-address-search`,
    terminal: [
      line.agent("● Ревью вернуло F-415: 2 блокирующих замечания"),
      line.agent("● B1: запрос к геокодеру уходит на каждую букву"),
      line.dim("  src/address/useAddressSearch.ts  +9 −3  пауза 300 мс"),
      line.agent("● B2: пустой ответ геокодера роняет список"),
      line.cmd("bun test src/address"),
      line.err(" ✗ address search › shows nothing found for an empty response"),
      line.out(
        "   TypeError: Cannot read properties of undefined (reading 'map')",
      ),
      line.out("     at AddressList (src/address/AddressList.tsx:14:22)"),
      line.ok(" 37 pass"),
      line.err(" 1 fail"),
      line.agent("● Чиню пустое состояние: «Ничего не нашли»"),
    ],
    dialogue: [
      {
        at: "08:55",
        from: "lead",
        to: "w2",
        text: "Бриф F-415: подсказки адреса при вводе от геокодера, не чаще одного запроса в 300 мс. Ветка `lotos/f-415-address-search`.",
      },
      {
        at: "10:40",
        from: "w2",
        to: "lead",
        text: "Готово, отдал Ревьюеру 1.",
      },
      {
        at: "11:16",
        from: "lead",
        to: "w2",
        text: "Ревью вернуло два блокирующих. Исправь и отдай на второй круг.",
      },
    ],
  }),
  agent({
    id: "w3",
    name: "Воркер 3",
    role: "worker",
    client: "antigravity",
    model: "Gemini Pro",
    account: "gemini-1",
    state: "idle",
    activity: "Ждёт задачу от лида",
    cwd: `${root}/lotos`,
    terminal: [line.dim("Сессия готова. Задач нет.")],
  }),
  agent({
    id: "r1",
    name: "Ревьюер 1",
    role: "reviewer",
    client: "claude",
    model: "Opus 5.5",
    account: "claude-1",
    state: "reviewing",
    activity: "Ревью F-409",
    taskId: "F-409",
    cwd: `${lotosWorktrees}/f-409-email-login`,
    terminal: [
      line.cmd("git diff main...lotos/f-409-email-login --stat"),
      line.out(" src/auth/EmailLogin.tsx   | 96 ++++++++++++"),
      line.out(" src/auth/magicLink.ts     | 41 +++++"),
      line.out(" ui/e2e/login.spec.ts      | 58 +++++++"),
      line.out(" 3 files changed, 195 insertions(+)"),
      line.agent("● Сверяю с акцептом F-409: выполнено 4 пункта из 5"),
      line.agent("● Проверяю срок жизни ссылки из письма"),
      line.warn("  ? ссылка живёт 24 ч, в задаче 15 мин"),
    ],
    dialogue: [
      {
        at: "09:58",
        from: "w1",
        to: "r1",
        text: "F-409 готов к ревью: коммит `7c2e118`, гейт #318 зелёный.",
      },
      {
        at: "10:02",
        from: "r1",
        to: "w1",
        text: "Беру. Начну с акцепта и срока жизни ссылки.",
      },
    ],
  }),
  agent({
    id: "r2",
    name: "Ревьюер 2",
    role: "reviewer",
    client: "codex",
    model: "GPT-6.2",
    account: "codex-1",
    state: "waiting",
    activity: "Ждёт F-412 на ревью",
    taskId: "F-412",
    cwd: `${root}/lotos`,
    terminal: [
      line.dim("Жду F-412. Ревью начнётся, когда лид передаст задачу."),
    ],
    dialogue: [
      {
        at: "11:25",
        from: "lead",
        to: "r2",
        text: "F-412 будет твоим на ревью, Воркер 1 закончит примерно через час.",
      },
      { at: "11:25", from: "r2", to: "lead", text: "Жду." },
    ],
  }),
];

const lotosTasks: Task[] = [
  task({
    id: "F-415",
    title: "Поиск по адресу",
    step: "worker",
    status: "returned",
    holder: "w2",
    branch: "lotos/f-415-address-search",
    updatedMinutes: 12,
    handoffs: [
      {
        at: "08:50",
        from: "pm",
        to: "lead",
        step: "lead",
        kind: "assign",
        note: "Владелец одобрил: подсказки адреса при вводе",
      },
      {
        at: "08:55",
        from: "lead",
        to: "w2",
        step: "worker",
        kind: "assign",
        note: "Бриф: подсказки от геокодера, не чаще раза в 300 мс",
      },
      {
        at: "10:40",
        from: "w2",
        to: "r1",
        step: "review",
        kind: "assign",
        note: "Готово: коммит 5d0b7aa, проверки зелёные",
      },
      {
        at: "11:15",
        from: "r1",
        to: "w2",
        step: "worker",
        kind: "return",
        note: "Вернул: 2 блокирующих замечания",
      },
    ],
    messages: [
      {
        at: "10:40",
        from: "w2",
        to: "r1",
        text: "Готово к ревью: `5d0b7aa`, гейт #317 зелёный.",
      },
      {
        at: "11:15",
        from: "r1",
        to: "w2",
        text: "Не принял. B1: запрос к геокодеру уходит на каждую букву, нужна пауза. B2: пустой ответ роняет список. Детали в ревью.",
      },
      {
        at: "11:17",
        from: "w2",
        to: "r1",
        text: "Принял оба. B1: пауза 300 мс. B2: покажу «Ничего не нашли».",
      },
      {
        at: "11:18",
        from: "r1",
        to: "lead",
        text: "F-415 вернул на второй круг.",
      },
    ],
    review: {
      reviewer: "r1",
      round: 1,
      verdict: "changes",
      findings: [
        {
          id: "B1",
          severity: "blocking",
          text: "Запрос к геокодеру уходит на каждую набранную букву: 9 запросов на «Лиговский».",
          where: "src/address/useAddressSearch.ts:27",
        },
        {
          id: "B2",
          severity: "blocking",
          text: "Пустой ответ геокодера роняет список: TypeError в консоли.",
          where: "src/address/AddressList.tsx:14",
        },
        {
          id: "N1",
          severity: "minor",
          text: "Скринридер не объявляет новые подсказки.",
          where: "src/address/AddressList.tsx:8",
        },
      ],
    },
    checks: gate("#319", "e19b3f4", {
      unit: ["failed", "1 из 38: пустой ответ геокодера"],
    }),
    merge: notReady(
      "Вернули на доработку: нужны исправления B1 и B2 и второй круг ревью.",
    ),
  }),
  task({
    id: "F-412",
    title: "Экран оплаты картой",
    step: "worker",
    status: "working",
    holder: "w1",
    branch: "lotos/f-412-payment-screen",
    updatedMinutes: 4,
    handoffs: [
      {
        at: "09:31",
        from: "owner",
        to: "pm",
        step: "pm",
        kind: "assign",
        note: "Вы попросили оплату картой на экране заказа",
      },
      {
        at: "09:48",
        from: "pm",
        to: "lead",
        step: "lead",
        kind: "assign",
        note: "План одобрен, передаю в работу",
      },
      {
        at: "10:05",
        from: "lead",
        to: "w1",
        step: "worker",
        kind: "assign",
        note: "Бриф: форма карты и 3-D Secure",
      },
    ],
    messages: [
      {
        at: "10:05",
        from: "lead",
        to: "w1",
        text: "Бриф F-412: номер, срок, CVC, 3-D Secure через редирект банка. Акцепт в задаче.",
      },
      {
        at: "10:07",
        from: "w1",
        to: "lead",
        text: "Принял. Начинаю с формы и проверки срока.",
      },
      {
        at: "11:20",
        from: "w1",
        to: "lead",
        text: "В песочнице банка нет тестовой карты с 3-D Secure 2.2. Проверить на 2.1?",
      },
      {
        at: "11:24",
        from: "lead",
        to: "w1",
        text: "Да, на 2.1. Для 2.2 заведу отдельную задачу.",
      },
      {
        at: "11:25",
        from: "lead",
        to: "r2",
        text: "F-412 будет твоим на ревью, Воркер 1 закончит примерно через час.",
      },
    ],
    checks: gate("#321", "a41c9e2", {
      unit: ["running", "идёт, 3 мин"],
      e2e: ["queued", "в очереди"],
      secrets: ["queued", "в очереди"],
    }),
    merge: notReady(
      "Нужны одобрение ревью и зелёные проверки последнего коммита.",
    ),
  }),
  task({
    id: "F-409",
    title: "Вход по почте",
    step: "review",
    status: "working",
    holder: "r1",
    branch: "lotos/f-409-email-login",
    updatedMinutes: 6,
    handoffs: [
      {
        at: "08:10",
        from: "pm",
        to: "lead",
        step: "lead",
        kind: "assign",
        note: "Вход по ссылке из письма, без пароля",
      },
      {
        at: "08:14",
        from: "lead",
        to: "w1",
        step: "worker",
        kind: "assign",
        note: "Бриф: одноразовая ссылка, срок 15 минут",
      },
      {
        at: "09:58",
        from: "w1",
        to: "r1",
        step: "review",
        kind: "assign",
        note: "Готово: коммит 7c2e118, гейт #318 зелёный",
      },
    ],
    messages: [
      {
        at: "09:58",
        from: "w1",
        to: "r1",
        text: "Готово к ревью. Ссылка из письма одноразовая, живёт 24 часа.",
      },
      {
        at: "10:02",
        from: "r1",
        to: "w1",
        text: "Беру. В задаче срок 15 минут, проверю.",
      },
    ],
    review: {
      reviewer: "r1",
      round: 1,
      verdict: "in_progress",
      findings: [
        {
          id: "B1",
          severity: "blocking",
          text: "Ссылка из письма живёт 24 часа, в задаче 15 минут.",
          where: "src/auth/magicLink.ts:12",
        },
      ],
    },
    checks: gate("#318", "7c2e118"),
    merge: notReady("Ждёт одобрения ревью."),
  }),
  task({
    id: "F-418",
    title: "Тёмная тема",
    step: "pm",
    status: "owner",
    holder: "pm",
    updatedMinutes: 2,
    handoffs: [
      {
        at: "09:52",
        from: "owner",
        to: "pm",
        step: "pm",
        kind: "assign",
        note: "Вы попросили тёмную тему без спешки",
      },
    ],
    messages: [
      {
        at: "09:59",
        from: "pm",
        to: "lead",
        text: "F-418 ждёт одобрения владельца, около двух дней работы. Учти в плане.",
      },
    ],
    merge: notReady("Ждёт вашего одобрения плана."),
  }),
  task({
    id: "F-416",
    title: "Округление суммы в корзине",
    step: "lead",
    status: "working",
    holder: "lead",
    branch: "lotos/f-416-cart-rounding",
    updatedMinutes: 1,
    handoffs: [
      {
        at: "09:10",
        from: "pm",
        to: "lead",
        step: "lead",
        kind: "assign",
        note: "Ошибка от владельца: в корзине 99,999 ₽",
      },
    ],
    messages: [
      {
        at: "11:30",
        from: "lead",
        to: "w3",
        text: "Готовлю бриф по F-416, через пару минут отдам тебе.",
      },
    ],
  }),
  task({
    id: "F-405",
    title: "Push-уведомления о статусе заказа",
    step: "merge",
    status: "merged",
    holder: null,
    branch: "lotos/f-405-order-push",
    updatedMinutes: 1100,
    handoffs: [
      {
        at: "10:20",
        from: "pm",
        to: "lead",
        step: "lead",
        kind: "assign",
        note: "Уведомления: принят, собран, в пути, доставлен",
      },
      {
        at: "10:31",
        from: "lead",
        to: "w2",
        step: "worker",
        kind: "assign",
        note: "Бриф: четыре статуса, без рекламы",
      },
      {
        at: "13:05",
        from: "w2",
        to: "r1",
        step: "review",
        kind: "assign",
        note: "Готово: коммит 2b7d4c0",
      },
      {
        at: "13:40",
        from: "r1",
        to: "w2",
        step: "worker",
        kind: "return",
        note: "Вернул: уведомление приходит дважды",
      },
      {
        at: "14:22",
        from: "w2",
        to: "r1",
        step: "review",
        kind: "assign",
        note: "Исправил: коммит b8e07d1",
      },
      {
        at: "14:51",
        from: "r1",
        to: "lead",
        step: "merge",
        kind: "assign",
        note: "Одобрено во втором круге",
      },
      {
        at: "15:02",
        from: "lead",
        to: null,
        step: "merge",
        kind: "merge",
        note: "Влито в main: 3f2a91c",
      },
    ],
    messages: [
      {
        at: "13:40",
        from: "r1",
        to: "w2",
        text: "Уведомление «в пути» приходит дважды: событие слушается в двух местах.",
      },
      {
        at: "14:22",
        from: "w2",
        to: "r1",
        text: "Убрал второй обработчик, добавил тест на одно уведомление.",
      },
      {
        at: "14:51",
        from: "r1",
        to: "lead",
        text: "Одобряю `b8e07d1`. Гейт #312 зелёный для той же головы.",
      },
    ],
    review: { reviewer: "r1", round: 2, verdict: "approved", findings: [] },
    checks: gate("#312", "b8e07d1"),
    merge: {
      status: "merged",
      note: "Влито после зелёного гейта для той же головы.",
      commit: "3f2a91c",
    },
  }),
];

const lotosAccounts: Account[] = [
  { name: "claude-1", client: "claude", fiveHour: 62, week: 41 },
  { name: "claude-2", client: "claude", fiveHour: 8, week: 12 },
  { name: "codex-1", client: "codex", fiveHour: 18, week: 70 },
  { name: "codex-2", client: "codex", fiveHour: 3, week: 9 },
  { name: "gemini-1", client: "antigravity", fiveHour: 5, week: 12 },
];

const lotos: Team = {
  agents: lotosAgents,
  tasks: lotosTasks,
  models,
  accounts: lotosAccounts,
};

// ---------------------------------------------------------------- Гранит (demo)

const granit: Team = {
  agents: [
    agent({
      id: "pm",
      name: "ПМ",
      role: "pm",
      client: "claude",
      model: "Sonnet 5.5",
      account: "claude-2",
      state: "waiting",
      activity: "Ждёт ваших вопросов",
      cwd: `${root}/granit`,
      terminal: [line.dim("Доска разобрана. Жду ваших вопросов.")],
    }),
    agent({
      id: "w1",
      name: "Воркер 1",
      role: "worker",
      client: "codex",
      model: "GPT-6.2",
      account: "codex-1",
      state: "working",
      activity: "Лимиты запросов",
      taskId: "F-88",
      cwd: `${root}/.worktrees/granit/f-88-rate-limits`,
      terminal: [
        line.agent("● Считаю запросы в окне 60 с на ключ API"),
        line.cmd("cargo test -p api rate_limit"),
        line.ok("test result: ok. 9 passed; 0 failed"),
        line.agent("● Добавляю заголовок Retry-After"),
      ],
    }),
    agent({
      id: "r1",
      name: "Ревьюер 1",
      role: "reviewer",
      client: "claude",
      model: "Opus 5.5",
      account: "claude-2",
      state: "idle",
      activity: "Ревью нет",
      cwd: `${root}/granit`,
      terminal: [line.dim("Сессия готова. Ревью нет.")],
    }),
  ],
  tasks: [
    task({
      id: "F-88",
      title: "Лимиты запросов к API",
      step: "worker",
      status: "working",
      holder: "w1",
      branch: "granit/f-88-rate-limits",
      updatedMinutes: 9,
      handoffs: [
        {
          at: "10:00",
          from: "pm",
          to: "w1",
          step: "worker",
          kind: "assign",
          note: "Лида нет: ПМ отдал задачу воркеру сам",
        },
      ],
      messages: [
        {
          at: "10:00",
          from: "pm",
          to: "w1",
          text: "Не больше 100 запросов в минуту на ключ, дальше 429 с Retry-After.",
        },
      ],
    }),
    // S3-T6: a task for each new part of the task view.
    ...granitTasks,
  ],
  questions: granitQuestions,
  names: granitNames,
  models,
  accounts: [
    { name: "claude-2", client: "claude", fiveHour: 8, week: 12 },
    { name: "codex-1", client: "codex", fiveHour: 18, week: 70 },
  ],
};

// ---------------------------------------------------------------- Синица (one)

const sinitsa: Team = {
  agents: [
    agent({
      id: "pm",
      name: "ПМ",
      role: "pm",
      client: "claude",
      model: "Sonnet 5.5",
      account: "claude-1",
      state: "waiting",
      activity: "Ждёт воркера",
      cwd: `${root}/sinitsa`,
      terminal: [line.dim("Жду, пока Воркер 1 закончит F-57.")],
    }),
    agent({
      id: "w1",
      name: "Воркер 1",
      role: "worker",
      client: "codex",
      model: "GPT-6.2",
      account: "codex-1",
      state: "working",
      activity: "Текст приветствия",
      taskId: "F-57",
      cwd: `${root}/.worktrees/sinitsa/f-57-greeting-text`,
      terminal: [
        line.agent("● Меняю текст приветствия бота"),
        line.dim("  src/greeting.ts  +3 −3"),
      ],
    }),
  ],
  tasks: [
    task({
      id: "F-57",
      title: "Текст приветствия",
      step: "worker",
      status: "working",
      holder: "w1",
      branch: "sinitsa/f-57-greeting-text",
      updatedMinutes: 1,
      handoffs: [
        {
          at: "12:00",
          from: "pm",
          to: "w1",
          step: "worker",
          kind: "assign",
          note: "Новый текст приветствия",
        },
      ],
      messages: [
        {
          at: "12:00",
          from: "pm",
          to: "w1",
          text: "Замени приветствие на текст из задачи.",
        },
      ],
    }),
  ],
  models,
  accounts: [
    { name: "claude-1", client: "claude", fiveHour: 1, week: 1 },
    { name: "codex-1", client: "codex", fiveHour: 1, week: 1 },
  ],
};

// ---------------------------------------------------------------- payments-gateway (worst)

const longAccount =
  "aleksandra.wisniewska-kowalczyk@northwind-industries-holdings.example.com";
const paymentsRoot = `${root}/.worktrees/payments-gateway`;
const longUrl =
  "https://acquirer.example.com/api/v3/payments/3ds2/challenge/notifications?merchant=northwind-industries-holdings&session=7f3c2a9e1b4d4f0e8a6c5b3d2e1f0a9b";

/** Titles of the payment topics in demo-fixtures.ts, in the same order. */
const paymentTitles = [
  "Частичный возврат по частично списанным платежам",
  "Загрузка доказательств по чарджбэкам",
  "Таймаут проверки 3-D Secure 2",
  "Оплата по QR через СБП",
  "Ключи идемпотентности для вебхуков",
  "Округление сумм в тенге и сумах",
  "Сплит-платежи между продавцами маркетплейса",
  "Выплаты продавцам в выходные",
  "Антифрод: лимиты частоты операций",
  "Фискализация чеков по 54-ФЗ",
  "Повторные списания по подпискам",
  "Проверка мерчанта Apple Pay",
  "Токенизация Google Pay",
  "Сверка с банковской выпиской",
  "Смена ключей подписи вебхуков",
  "Кириллица в PDF-счетах",
  "Проверка мерчантов при подключении (KYC)",
  "Часовые пояса в отчёте о расчётах",
  "Кэш справочника BIN",
  "Срок действия платёжных ссылок",
  "Напоминания о сроках по спорам",
  "Аудит двойной записи в леджере",
  "Переключение на резервного эквайера",
  "Перенос токенизированных карт",
  "Возврат на исходный способ оплаты",
  "Пересчёт подписки при смене тарифа",
  "Расчёт НДС 20%",
  "Доступность платёжной формы",
  "Ограничение запросов для каждого мерчанта",
];

const paymentSlugs = [
  "refund-partial-captures",
  "chargeback-evidence-upload",
  "3ds2-challenge-timeout",
  "sbp-qr-payments",
  "idempotency-keys-for-webhooks",
  "currency-rounding-kzt-uzs",
  "split-payments-marketplace-sellers",
  "payout-schedule-weekends",
  "fraud-rules-velocity-checks",
  "receipt-fiscalization-54fz",
  "recurring-billing-retry-policy",
  "apple-pay-merchant-validation",
  "google-pay-tokenization",
  "bank-statement-reconciliation",
  "webhook-signature-rotation",
  "invoice-pdf-cyrillic-fonts",
  "merchant-onboarding-kyc",
  "settlement-report-timezones",
  "card-bin-lookup-cache",
  "payment-links-expiry",
  "dispute-deadline-reminders",
  "ledger-double-entry-audit",
  "acquirer-failover-routing",
  "tokenized-cards-migration",
  "refund-to-original-method",
  "subscription-proration",
  "tax-calculation-vat-20",
  "payment-form-accessibility",
  "rate-limits-per-merchant",
];

const securityReviewer =
  "Ревьюер безопасности платёжного контура и сверки с банком";
const incidentWorker =
  "Воркер для срочных исправлений после инцидента с двойным списанием";

function paymentsAgent(
  id: string,
  name: string,
  role: Agent["role"],
  client: ClientId,
  model: string,
  account: string | null,
  state: AgentState,
  activity: string,
  extra: Partial<Agent> = {},
): Agent {
  return agent({
    id,
    name,
    role,
    client,
    model,
    account,
    state,
    activity,
    cwd: `${root}/payments-gateway`,
    terminal: [line.dim("Сессия готова.")],
    ...extra,
  });
}

const paymentsAgents: Agent[] = [
  paymentsAgent(
    "pm",
    "ПМ",
    "pm",
    "claude",
    "Opus 5.5",
    "claude-1",
    "working",
    "Говорит с вами",
  ),
  paymentsAgent(
    "lead",
    "Лид",
    "lead",
    "claude",
    "Opus 5.5",
    "claude-1",
    "working",
    "Раздаёт задачи: в очереди 5",
  ),
  paymentsAgent(
    "w1",
    "Воркер 1",
    "worker",
    "codex",
    "GPT-6.2",
    "codex-1",
    "working",
    "Сплит-платежи",
    { taskId: "PAY-1007" },
  ),
  paymentsAgent(
    "w2",
    "Воркер 2",
    "worker",
    "codex",
    "GPT-6.2",
    "codex-1",
    "working",
    "Готовит третий круг ревью",
    {
      taskId: "PAY-1005",
      cwd: `${paymentsRoot}/pay-1005-idempotency-keys-for-webhooks`,
      terminal: [
        line.agent("● Ревью вернуло PAY-1005 второй раз: 4 блокирующих"),
        line.cmd("bun test src/webhooks/idempotency.test.ts"),
        line.err(
          " ✗ idempotency › a retried webhook with the same key is applied exactly once",
        ),
        line.out(
          '   Error: duplicate key value violates unique constraint "idempotency_keys_merchant_id_key_hash_created_at_partition_2026_12_idx"',
        ),
        line.out(
          `     at IdempotencyStore.reserve (${paymentsRoot}/pay-1005-idempotency-keys-for-webhooks/src/webhooks/store/IdempotencyStore.ts:118:17)`,
        ),
        line.out(`   while delivering ${longUrl}`),
        line.err(" 1 fail"),
        line.agent(
          "● Переношу резерв ключа в одну транзакцию с записью платежа",
        ),
      ],
      dialogue: [
        {
          at: "11:02",
          from: "lead",
          to: "w2",
          text: `Готовь третий круг. Повтор вебхука от эквайера должен давать ровно одну запись. Пример запроса: ${longUrl}`,
        },
      ],
    },
  ),
  paymentsAgent(
    "w3",
    "Воркер 3",
    "worker",
    "codex",
    "GPT-6.2",
    "codex-2",
    "stuck",
    "Таймаут 3-D Secure",
    {
      taskId: "PAY-1003",
      stateMinutes: 47,
      cwd: `${paymentsRoot}/pay-1003-3ds2-challenge-timeout`,
      terminal: [
        line.agent("● Запускаю e2e на песочнице эквайера"),
        line.cmd("bun run e2e -- --grep 3ds2"),
        line.out("Running 6 tests using 1 worker"),
        line.dim("  [1/6] 3ds2 › challenge times out after 10 minutes"),
      ],
    },
  ),
  paymentsAgent(
    "w4",
    "Воркер 4",
    "worker",
    "antigravity",
    "Gemini Pro",
    "gemini-1",
    "stopped",
    "Остановлен вами",
    {
      taskId: "PAY-1008",
      terminal: [
        line.agent("● Считаю расписание выплат на выходные"),
        line.dim("^C"),
        line.warn("■ Остановлен владельцем"),
      ],
    },
  ),
  paymentsAgent(
    "w5",
    "Воркер 5",
    "worker",
    "qwen",
    "Qwen3 Coder",
    null,
    "no_account",
    "Не может начать: нет аккаунта",
    {
      taskId: "PAY-1004",
      terminal: [
        line.cmd("qwen"),
        line.err("Не удалось войти: аккаунт для этого агента не выбран."),
      ],
    },
  ),
  paymentsAgent(
    "w6",
    "Воркер 6",
    "worker",
    "claude",
    "Sonnet 5.5",
    "claude-2",
    "limit",
    "Ждёт сброса лимита",
    {
      taskId: "PAY-1017",
      limitReset: "13:00",
      stateMinutes: 38,
      terminal: [
        line.agent("● Проверка мерчантов: документы и статусы"),
        line.err("Лимит аккаунта claude-2 исчерпан. Сброс в 13:00."),
      ],
    },
  ),
  paymentsAgent(
    "w7",
    incidentWorker,
    "worker",
    "codex",
    "GPT-6.2",
    "codex-1",
    "working",
    "Отчёт о возвратах для бухгалтерии",
    { taskId: "PAY-1030" },
  ),
  paymentsAgent(
    "r1",
    "Ревьюер 1",
    "reviewer",
    "claude",
    "Opus 5.5",
    "claude-1",
    "reviewing",
    "Ревью PAY-1011",
    { taskId: "PAY-1011" },
  ),
  paymentsAgent(
    "r2",
    securityReviewer,
    "reviewer",
    "claude",
    "claude-opus-5-5-20261115-extended-thinking",
    longAccount,
    "waiting",
    "Ждёт третий круг PAY-1005",
    { taskId: "PAY-1005" },
  ),
  paymentsAgent(
    "r3",
    "Ревьюер 3",
    "reviewer",
    "qwen",
    "Qwen3 Coder",
    "qwen-1",
    "waiting",
    "Ждёт задачу на ревью",
  ),
];

interface PaymentPlan {
  step: TaskStep;
  status: Task["status"];
  holder: string | null;
}

/** Where each payment task is, by topic index. */
const paymentPlans: Record<number, PaymentPlan> = {
  2: { step: "worker", status: "working", holder: "w3" },
  3: { step: "worker", status: "working", holder: "w5" },
  4: { step: "worker", status: "returned", holder: "w2" },
  6: { step: "worker", status: "working", holder: "w1" },
  7: { step: "worker", status: "working", holder: "w4" },
  9: { step: "pm", status: "owner", holder: "pm" },
  10: { step: "review", status: "working", holder: "r1" },
  12: { step: "worker", status: "failed", holder: "w1" },
  16: { step: "worker", status: "working", holder: "w6" },
  13: { step: "review", status: "waiting", holder: "r3" },
  18: { step: "merge", status: "waiting", holder: "lead" },
  20: { step: "lead", status: "waiting", holder: "lead" },
  21: { step: "lead", status: "waiting", holder: "lead" },
  22: { step: "lead", status: "waiting", holder: "lead" },
  24: { step: "lead", status: "waiting", holder: "lead" },
  26: { step: "lead", status: "waiting", holder: "lead" },
  27: { step: "pm", status: "working", holder: "pm" },
  28: { step: "pm", status: "working", holder: "pm" },
};

const mergedTopics = new Set([0, 1, 5, 8, 11, 14, 15, 17, 19, 23, 25]);

const stepHolder: Record<TaskStep, string> = {
  pm: "pm",
  lead: "lead",
  worker: "w1",
  review: "r1",
  merge: "lead",
};

/**
 * The handoffs a task went through to reach its step, one per step, from the
 * owner on. `holders` names who held a step when it was not the usual agent.
 */
function pathTo(
  id: string,
  step: TaskStep,
  holders: Partial<Record<TaskStep, string>> = {},
): Handoff[] {
  const steps: TaskStep[] = ["pm", "lead", "worker", "review", "merge"];
  const handoffs: Handoff[] = [];
  let from = "owner";
  steps.slice(0, steps.indexOf(step) + 1).forEach((current, index) => {
    const to = holders[current] ?? stepHolder[current];
    handoffs.push({
      at: `09:${String(10 + index * 7).padStart(2, "0")}`,
      from,
      to,
      step: current,
      kind: "assign",
      note: index === 0 ? `Вы поставили ${id}` : "Передал на следующий шаг",
    });
    from = to;
  });
  return handoffs;
}

const paymentTasks: Task[] = paymentTitles.map((title, index) => {
  const id = `PAY-${1001 + index}`;
  const branch = `feature/pay-${1001 + index}-${paymentSlugs[index] ?? ""}`;
  if (mergedTopics.has(index)) {
    const commit = (0x3a1c0f0 + index * 4099).toString(16).slice(0, 7);
    return task({
      id,
      title,
      step: "merge",
      status: "merged",
      holder: null,
      branch,
      updatedMinutes: 1500 + index * 60,
      handoffs: [
        ...pathTo(id, "merge"),
        {
          at: "10:05",
          from: "lead",
          to: null,
          step: "merge",
          kind: "merge",
          note: `Влито в main: ${commit}`,
        },
      ],
      review: { reviewer: "r1", round: 1, verdict: "approved", findings: [] },
      checks: gate(`#${200 + index}`, commit),
      merge: {
        status: "merged",
        note: null,
        commit,
      },
    });
  }
  const plan = paymentPlans[index] ?? {
    step: "lead",
    status: "waiting",
    holder: "lead",
  };
  return task({
    id,
    title,
    branch,
    updatedMinutes: 3 + index * 11,
    ...plan,
    handoffs: pathTo(
      id,
      plan.step,
      plan.holder ? { [plan.step]: plan.holder } : {},
    ),
    messages:
      plan.step === "worker" || plan.step === "review"
        ? [
            {
              at: "09:30",
              from: "lead",
              to: plan.step === "worker" ? (plan.holder ?? "w1") : "w1",
              text: `Бриф ${id}: ${title}. Ветка \`${branch}\`.`,
            },
          ]
        : [],
    checks:
      plan.status === "failed"
        ? gate(`#${300 + index}`, "c0ffee1", {
            e2e: ["failed", "WebKit 390 px: кнопка «Оплатить» под клавиатурой"],
          })
        : plan.step === "review"
          ? gate(`#${300 + index}`, "9d1e2f3")
          : null,
  });
});

/** The failed review: returned a second time, four blocking findings, long values. */
const idempotency = paymentTasks[4];
if (idempotency) {
  idempotency.handoffs = [
    ...pathTo(idempotency.id, "review", { worker: "w2", review: "r2" }),
    {
      at: "10:12",
      from: "r2",
      to: "w2",
      step: "worker",
      kind: "return",
      note: "Вернул: 3 блокирующих",
    },
    {
      at: "10:41",
      from: "w2",
      to: "r2",
      step: "review",
      kind: "assign",
      note: "Исправил, второй круг",
    },
    {
      at: "10:58",
      from: "r2",
      to: "w2",
      step: "worker",
      kind: "return",
      note: "Вернул снова: 4 блокирующих, гонка при повторе вебхука не закрыта",
    },
  ];
  idempotency.messages = [
    {
      at: "10:12",
      from: "r2",
      to: "w2",
      text: `Повтор вебхука даёт две записи платежа. Воспроизведение: два одинаковых POST на ${longUrl} с разницей 40 мс.`,
    },
    {
      at: "10:41",
      from: "w2",
      to: "r2",
      text: "Добавил уникальный индекс по ключу идемпотентности.",
    },
    {
      at: "10:58",
      from: "r2",
      to: "w2",
      text: "Индекс есть, но резерв ключа и запись платежа в разных транзакциях: второй запрос падает с 500 вместо 200 с прежним ответом. Плюс ключ хранится вечно.",
    },
    {
      at: "11:02",
      from: "lead",
      to: "w2",
      text: "Готовь третий круг. Если не сойдётся, разберём вместе с ревьюером.",
    },
    {
      at: "11:03",
      from: "w2",
      to: "lead",
      text: `Понял. Переношу резерв в одну транзакцию: \`${paymentsRoot}/pay-1005-idempotency-keys-for-webhooks/src/webhooks/store/IdempotencyStore.ts\`.`,
    },
  ];
  idempotency.review = {
    reviewer: "r2",
    round: 2,
    verdict: "changes",
    findings: [
      {
        id: "B1",
        severity: "blocking",
        text: "Резерв ключа и запись платежа в разных транзакциях: повтор вебхука получает 500 вместо 200 с прежним ответом.",
        where:
          "src/webhooks/store/IdempotencyStore.ts:118 (IdempotencyStore.reserve)",
      },
      {
        id: "B2",
        severity: "blocking",
        text: "Ключи идемпотентности хранятся бессрочно: таблица растёт на 2 млн строк в день.",
        where: "migrations/20261204_idempotency_keys.sql:9",
      },
      {
        id: "B3",
        severity: "blocking",
        text: "Подпись вебхука проверяется после резерва ключа: чужой запрос занимает ключ.",
        where: "src/webhooks/handler.ts:41",
      },
      {
        id: "B4",
        severity: "blocking",
        text: "Нет теста на два одновременных повтора с одним ключом.",
        where: null,
      },
      {
        id: "N1",
        severity: "minor",
        text: "Имя индекса длиннее 63 символов, Postgres его обрежет: idempotency_keys_merchant_id_key_hash_created_at_partition_2026_12_idx.",
        where: "migrations/20261204_idempotency_keys.sql:14",
      },
    ],
  };
  idempotency.checks = gate("#344", "6e0d9b2", {
    unit: ["failed", "2 из 640: повтор вебхука"],
    e2e: ["failed", "Chromium и WebKit: 500 на повторе"],
  });
  idempotency.merge = notReady(
    "Вернули второй раз: нужны исправления B1–B4, зелёные проверки и одобрение ревью.",
  );
}

paymentTasks.push(
  task({
    id: "PAY-1030",
    title:
      "Отчёт о возвратах для бухгалтерии по регионам и валютам с учётом НДС, частичных списаний и возвратов на исходный способ оплаты за прошлый квартал",
    step: "worker",
    status: "working",
    holder: "w7",
    branch:
      "feature/pay-1030-otchyot-o-vozvratakh-dlya-buhgalterii-po-regionam-i-valyutam-s-uchyotom-nds",
    updatedMinutes: 59,
    handoffs: pathTo("PAY-1030", "worker", { worker: "w7" }),
  }),
);

const payments: Team = {
  agents: paymentsAgents,
  tasks: paymentTasks,
  models,
  accounts: [
    { name: "claude-1", client: "claude", fiveHour: 91, week: 77 },
    {
      name: "claude-2",
      client: "claude",
      fiveHour: 100,
      week: 64,
      reset: "13:00",
    },
    { name: longAccount, client: "claude", fiveHour: 12, week: 30 },
    { name: "codex-1", client: "codex", fiveHour: 74, week: 98 },
    { name: "codex-2", client: "codex", fiveHour: 0, week: 0 },
    { name: "gemini-1", client: "antigravity", fiveHour: 5, week: 12 },
    { name: "qwen-1", client: "qwen", fiveHour: 33, week: 20 },
    { name: "qwen-2", client: "qwen", fiveHour: 0, week: 2 },
  ],
};

// ---------------------------------------------------------------- long name (worst)

const longProject: Team = {
  agents: [
    paymentsAgent(
      "pm",
      "ПМ",
      "pm",
      "claude",
      "Opus 5.5",
      "claude-1",
      "working",
      "Говорит с вами",
      {
        cwd: `${root}/integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv`,
      },
    ),
    paymentsAgent(
      "w1",
      "Воркер по отчётности для бухгалтерии фермерских хозяйств",
      "worker",
      "codex",
      "GPT-6.2",
      longAccount,
      "working",
      "Отчёт о возвратах по регионам",
      {
        taskId: "PAY-2207",
        cwd: `${root}/.worktrees/integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv/pay-2207-otchyot-o-vozvratakh-dlya-buhgalterii-po-regionam`,
      },
    ),
  ],
  tasks: [
    task({
      id: "PAY-2207",
      title:
        "Отчёт о возвратах для бухгалтерии по регионам и валютам с учётом НДС",
      step: "worker",
      status: "working",
      holder: "w1",
      branch:
        "feature/pay-2207-otchyot-o-vozvratakh-dlya-buhgalterii-po-regionam-i-valyutam-s-uchyotom-nds",
      updatedMinutes: 17,
      handoffs: pathTo("PAY-2207", "worker"),
    }),
  ],
  models,
  accounts: [
    { name: "claude-1", client: "claude", fiveHour: 20, week: 10 },
    { name: longAccount, client: "codex", fiveHour: 40, week: 55 },
  ],
};

/** Teams by dataset and project key; a project absent here has no team. */
export const demoTeams: Partial<
  Record<DemoDataset, Readonly<Record<string, Team>>>
> = {
  demo: { lotos, granit },
  worst: {
    "payments-gateway": payments,
    "integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv": longProject,
    // S3-T6: 300 tasks and the longest values of the task view.
    "shuju-tongbu-fuwu": syncTeam,
  },
  one: { sinitsa },
};
