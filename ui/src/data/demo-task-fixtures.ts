// Demo and worst-case data for the parts of a task that S3-T6 adds (tasks.md
// 9.2): the request, delivery of messages, questions to the owner, review
// rounds with the lead's checks, check attempts, the nine merge items, stacks
// and the close record. Гранит (demo) shows each state once; 数据同步服务
// (worst) carries 300 tasks and the longest values. Every value is what a real
// team could produce.
import type {
  Agent,
  CheckAttempt,
  CheckItem,
  Checks,
  CloseRecord,
  Handoff,
  Merge,
  MergeItem,
  MergeItemName,
  OwnerQuestion,
  ReviewLog,
  Task,
  TaskMessage,
  TaskStep,
  Team,
} from "../team/team-source";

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

const memberItems: readonly MergeItemName[] = [
  "head_is_tip",
  "worktree_clean",
  "review_approved",
  "review_independent",
  "findings_settled",
  "files_named",
  "no_attribution",
];

/** Items of one task: each passes unless listed. */
function itemsOf(
  names: readonly MergeItemName[],
  changed: Partial<Record<MergeItemName, [MergeItem["state"], string | null]>>,
): MergeItem[] {
  return names.map((name) => {
    const [state, reason] = changed[name] ?? ["pass", null];
    return { name, state, reason };
  });
}

function wholeItems(
  changed: Partial<
    Record<MergeItemName, [MergeItem["state"], string | null]>
  > = {},
): MergeItem[] {
  return itemsOf(["base_contained", "ci_passed"], changed);
}

function attempt(
  run: string,
  number: number,
  status: CheckAttempt["status"],
  more: Partial<CheckAttempt> = {},
): CheckAttempt {
  return {
    run,
    attempt: number,
    url: `https://github.com/example/granit/actions/runs/${run.replace("#", "")}/attempts/${String(number)}`,
    status,
    refused: null,
    superseded: false,
    ...more,
  };
}

/** The required check `gate` with its attempts, newest first. */
function gateChecks(
  run: string,
  head: string,
  attempts: CheckAttempt[],
  more: CheckItem[] = [],
): Checks {
  const counted = attempts.filter(
    (item) => !item.superseded && item.refused === null,
  );
  const status = counted[0]?.status ?? attempts[0]?.status ?? "queued";
  const items: CheckItem[] = [
    {
      name: "gate",
      status,
      detail:
        status === "passed"
          ? "все задания прошли"
          : status === "failed"
            ? "упало задание e2e"
            : "идёт",
      attempts,
    },
    ...more,
  ];
  const all = items.map((item) => item.status);
  return {
    run,
    head,
    status: all.includes("failed")
      ? "failed"
      : all.includes("running")
        ? "running"
        : all.includes("queued")
          ? "queued"
          : "passed",
    items,
  };
}

function closed(spec: Partial<CloseRecord> & Pick<CloseRecord, "outcome">) {
  const record: CloseRecord = {
    at: "вчера, 18:20",
    by: "lead",
    supersededBy: null,
    note: null,
    gate: "pass",
    firstGate: "pass",
    reviews: 1,
    verdict: "approve",
    accepted: "review",
    serious: 0,
    findings: { fixed: 0, backlog: 0, dropped: 0, open: 0 },
    rollback: 0,
    commits: [],
    size: { files: 3, added: 48, deleted: 12 },
    typed: [],
    missing: [],
    ...spec,
  };
  return record;
}

function path(
  key: string,
  to: TaskStep,
  holders: Partial<Record<TaskStep, string>> = {},
): Handoff[] {
  const who: Record<TaskStep, string> = {
    pm: "pm",
    lead: "lead",
    worker: "w2",
    review: "r1",
    merge: "lead",
    ...holders,
  };
  const order: TaskStep[] = ["pm", "lead", "worker", "review", "merge"];
  const notes: Record<TaskStep, string> = {
    pm: "",
    lead: `${key}: владелец одобрил, бриф у лида`,
    worker: "Бриф и ветка готовы",
    review: "Готово к ревью",
    merge: "Ревью одобрило",
  };
  const handoffs: Handoff[] = [];
  for (let index = 1; index <= order.indexOf(to); index += 1) {
    const step = order[index] ?? "pm";
    const from = order[index - 1] ?? "pm";
    handoffs.push({
      at: `${String(9 + index).padStart(2, "0")}:${String(5 * index).padStart(2, "0")}`,
      from: who[from],
      to: who[step],
      step,
      kind: "assign",
      note: notes[step],
    });
  }
  return handoffs;
}

// ---------------------------------------------------------------- Гранит (demo)

/** Roles of Гранит that hold tasks but are not on its roster now. */
export const granitNames: Record<string, string> = {
  lead: "Лид",
  w2: "Воркер 2",
  w3: "Воркер 3",
  r2: "Ревьюер 2",
  r3: "Ревьюер 3",
};

const ownerWords = (text: string, at: string) => ({
  text,
  at,
  source: "чат с ПМ",
});

export const granitQuestions: OwnerQuestion[] = [
  {
    id: "granit-q1",
    taskId: "F-90",
    from: "lead",
    text: "Поле instance в ответе об ошибке: id запроса или путь? От этого зависит, что клиенты увидят в своих логах.",
    at: "11:52",
    minutes: 8,
  },
  {
    id: "granit-q2",
    taskId: null,
    from: "pm",
    text: "Нагрузочную проверку лимитов гонять на стенде ночью, когда клиентов меньше, или днём, чтобы смотреть самим?",
    at: "11:20",
    minutes: 40,
  },
];

const deliveries: TaskMessage[] = [
  {
    id: "granit-m1",
    at: "10:12",
    from: "lead",
    to: "w2",
    kind: "note",
    text: "Бриф: список разрешённых сетей хранится у ключа, проверка до лимитов.",
    delivery: { state: "acked", reach: "nudge" },
  },
  {
    id: "granit-m2",
    at: "10:40",
    from: "r2",
    to: "w2",
    kind: "note",
    text: "Посмотри, как IPv6 с префиксом /64 попадает в список.",
    delivery: { state: "delivered", reach: "nudge" },
  },
  {
    id: "granit-m3",
    at: "11:05",
    from: "owner",
    to: "w2",
    kind: "note",
    text: "Пустой список значит «любой адрес», не «никакой».",
    delivery: { state: "queued", reach: "nudge" },
  },
  {
    id: "granit-m4",
    at: "11:08",
    from: "lead",
    to: "w2",
    kind: "note",
    text: "После правки обнови схему в docs/api.md.",
    delivery: { state: "queued", reach: "on_read" },
  },
  {
    id: "granit-m5",
    at: "11:10",
    from: "lead",
    to: "r3",
    kind: "notice",
    text: "F-91 будет на ревью после обеда.",
    delivery: { state: "queued", reach: "stopped" },
  },
  {
    id: "granit-m6",
    at: "11:14",
    from: "lead",
    to: "r2",
    kind: "note",
    text: "Ревью F-91 отдаю Ревьюеру 3.",
    delivery: { state: "failed", reach: "nudge", failed: "role_removed" },
  },
];

const f93Log: ReviewLog = {
  maxRounds: 2,
  entries: [
    {
      kind: "review",
      id: "f93-r1",
      round: 1,
      reviewer: "r1",
      makers: ["anthropic"],
      verdict: "changes",
      at: "10:30",
      reportId: "f93-report-1",
      coverage: { kind: "stale", commit: "3f2a9c1" },
      sameMaker: null,
      findingIds: ["B1", "M1"],
      unnamed: [],
    },
    {
      kind: "review",
      id: "f93-r2",
      round: 2,
      reviewer: "r1",
      makers: ["anthropic"],
      verdict: "changes",
      at: "11:40",
      reportId: "f93-report-2",
      coverage: { kind: "same" },
      sameMaker: null,
      findingIds: ["B1", "B2"],
      unnamed: ["src/webhooks/retry.rs"],
    },
  ],
  findings: [
    {
      id: "B1",
      text: "Повтор вебхука после 500 уходит сразу, без паузы: клиент с упавшим сервером получит десять запросов за секунду.",
      where: "src/webhooks/retry.rs:41",
      severities: ["minor", "blocking"],
      action: null,
    },
    {
      id: "B2",
      text: "Подпись считается по телу до сжатия, а клиент проверяет сжатое.",
      where: "src/webhooks/sign.rs:18",
      severities: ["blocking"],
      action: null,
    },
    {
      id: "M1",
      text: "Имя заголовка с подписью стоит вынести в константу.",
      where: "src/webhooks/sign.rs:7",
      severities: ["minor"],
      action: { action: "dropped", ref: "так в соседних модулях" },
    },
  ],
};

const f94Log: ReviewLog = {
  maxRounds: 2,
  entries: [
    {
      kind: "review",
      id: "f94-r1",
      round: 1,
      reviewer: "r1",
      makers: ["anthropic"],
      verdict: "changes",
      at: "09:50",
      reportId: "f94-report-1",
      coverage: { kind: "stale", commit: "e5d0a13" },
      sameMaker: null,
      findingIds: ["B1", "M1"],
      unnamed: [],
    },
    {
      kind: "verification",
      id: "f94-v1",
      by: "lead",
      cause: "findings",
      at: "10:35",
      reportId: "f94-verify-1",
      coverage: { kind: "stale", commit: "9a7f2b4" },
      outside: [],
      whyBounded: null,
    },
    {
      kind: "review",
      id: "f94-r2",
      round: 2,
      reviewer: "r1",
      makers: ["anthropic"],
      verdict: "approve",
      at: "11:15",
      reportId: "f94-report-2",
      coverage: { kind: "carried", commit: "c41d7e2" },
      sameMaker: null,
      findingIds: [],
      unnamed: [],
    },
  ],
  findings: [
    {
      id: "B1",
      text: "Два одинаковых POST с одним ключом в одну миллисекунду оба доходят до банка.",
      where: "src/payments/idempotency.rs:63",
      severities: ["blocking"],
      action: { action: "fixed", ref: "c41d7e2" },
    },
    {
      id: "M1",
      text: "Ключи стоит чистить по расписанию, а не при каждом запросе.",
      where: null,
      severities: ["minor"],
      action: { action: "backlog", ref: "F-104" },
    },
  ],
};

const f95Log: ReviewLog = {
  maxRounds: 2,
  entries: [
    {
      kind: "review",
      id: "f95-r1",
      round: 1,
      reviewer: "r1",
      makers: ["anthropic"],
      verdict: "approve",
      at: "09:40",
      reportId: "f95-report-1",
      coverage: { kind: "stale", commit: "b2c9e70" },
      sameMaker:
        "на проекте только аккаунты Claude, а автор тоже писал на Claude",
      findingIds: [],
      unnamed: [],
    },
    {
      kind: "verification",
      id: "f95-v1",
      by: "lead",
      cause: "ci",
      at: "10:55",
      reportId: "f95-verify-1",
      coverage: { kind: "same" },
      outside: ["src/cache/ttl.rs"],
      whyBounded:
        "одна строка: срок жизни кэша 30 с вместо 3 с, тест упал из-за него",
    },
  ],
  findings: [],
};

const allFailing: Merge = {
  status: "not_ready",
  note: null,
  commit: null,
  target: "main",
  items: wholeItems({
    base_contained: ["fail", "behind"],
    ci_passed: ["fail", "conclusion"],
  }),
  members: [
    {
      task: "F-96",
      items: itemsOf(memberItems, {
        head_is_tip: ["fail", "moved"],
        worktree_clean: ["fail", "dirty"],
        review_approved: ["fail", "changes"],
        review_independent: ["fail", "same_vendor"],
        findings_settled: ["fail", "open"],
        files_named: ["fail", "unnamed"],
        no_attribution: ["fail", "found"],
      }),
    },
  ],
  approval: null,
};

const stack: Merge = {
  status: "not_ready",
  note: null,
  commit: null,
  target: "main",
  items: wholeItems({ ci_passed: ["pending", "running"] }),
  members: [
    { task: "F-97", items: itemsOf(memberItems, {}) },
    {
      task: "F-98",
      items: itemsOf(memberItems, {
        review_approved: ["pending", "none"],
        findings_settled: ["pending", null],
      }),
    },
  ],
  approval: null,
};

const longBrief = [
  "Что сделать: перенести заказы из таблицы orders в схему v2 без остановки API.",
  "Порядок: сначала двойная запись в обе схемы, затем перенос старых строк пачками по 5 000, затем чтение из v2 и только потом удаление старой таблицы.",
  "Чего не делать: не блокировать таблицу целиком, не менять публичные поля ответа /v2/orders, не трогать отчёты бухгалтерии.",
  "Как проверить: на копии базы со стенда перенос 1,2 млн строк укладывается в 20 минут, а p95 ответа /v2/orders во время переноса не выше 180 мс.",
  "Что вернуть: коммит, отчёт с числами переноса и список файлов изменения.",
].join("\n\n");

export const granitTasks: Task[] = [
  task({
    id: "F-90",
    title: "Ответы об ошибках в формате RFC 9457",
    step: "lead",
    status: "owner",
    holder: "lead",
    branch: "granit/f-90-problem-details",
    updatedMinutes: 8,
    offers: "commit",
    request: {
      words: [
        ownerWords(
          "давайте ошибки отдавать нормально, по стандарту, а то клиенты каждый раз спрашивают что значит 400",
          "сегодня, 09:12",
        ),
      ],
      body: "Все ответы 4xx и 5xx в формате application/problem+json: type, title, status, detail, instance.",
    },
    handoffs: path("F-90", "lead"),
    messages: [
      {
        id: "granit-q1",
        at: "11:52",
        from: "lead",
        to: "owner",
        kind: "question",
        text: "Поле instance в ответе об ошибке: id запроса или путь? От этого зависит, что клиенты увидят в своих логах.",
      },
    ],
  }),
  task({
    id: "F-91",
    title: "Ключи API с ограничением по IP",
    step: "worker",
    status: "working",
    holder: "w2",
    branch: "granit/f-91-ip-allowlist",
    updatedMinutes: 3,
    offers: "commit",
    request: {
      words: [
        ownerWords(
          "партнёры просят чтобы ключ работал только с их серверов",
          "вчера, 17:40",
        ),
      ],
      body: "У ключа API список разрешённых сетей (IPv4 и IPv6, CIDR). Запрос с другого адреса получает 403.",
    },
    handoffs: path("F-91", "worker"),
    messages: deliveries,
  }),
  task({
    id: "F-92",
    title: "Пагинация курсором в /v2/orders",
    step: "worker",
    status: "working",
    holder: "w3",
    branch: "granit/f-92-cursor-pagination",
    updatedMinutes: 26,
    holderEnded: "11:34",
    holderStop: { reason: "turn_ended", evidence: "turn_report" },
    offers: "commit",
    handoffs: path("F-92", "worker", { worker: "w3" }),
    messages: [
      {
        id: "granit-m7",
        at: "11:30",
        from: "w3",
        to: "lead",
        kind: "note",
        text: "Курсор готов, осталось обновить клиента в примерах.",
        delivery: { state: "acked", reach: "nudge" },
      },
    ],
  }),
  task({
    id: "F-93",
    title: "Вебхуки о смене статуса заказа",
    step: "worker",
    status: "returned",
    holder: "w2",
    branch: "granit/f-93-order-webhooks",
    updatedMinutes: 20,
    offers: "commit",
    rounds: { used: 2, max: 2 },
    reviewLog: f93Log,
    handoffs: [
      ...path("F-93", "review"),
      {
        at: "11:40",
        from: "r1",
        to: "w2",
        step: "worker",
        kind: "return",
        note: "Второй круг: B1 стал блокирующим, новый B2",
      },
    ],
    checks: gateChecks("#521", "8b1e004", [attempt("#521", 1, "passed")]),
    merge: {
      status: "not_ready",
      note: null,
      commit: null,
      target: "main",
      items: wholeItems(),
      members: [
        {
          task: "F-93",
          items: itemsOf(memberItems, {
            review_approved: ["fail", "changes"],
            findings_settled: ["fail", "open"],
            files_named: ["fail", "unnamed"],
          }),
        },
      ],
      approval: null,
    },
  }),
  task({
    id: "F-94",
    title: "Идемпотентность POST /v2/payments",
    step: "merge",
    status: "waiting",
    holder: "lead",
    branch: "granit/f-94-idempotency",
    updatedMinutes: 14,
    offers: "commit",
    rounds: { used: 2, max: 2 },
    reviewLog: f94Log,
    handoffs: path("F-94", "merge"),
    checks: gateChecks("#530", "d8f61a2", [attempt("#530", 1, "passed")]),
    merge: {
      status: "ready",
      note: null,
      commit: null,
      target: "main",
      items: wholeItems(),
      members: [{ task: "F-94", items: itemsOf(memberItems, {}) }],
      approval: { by: "lead", at: "11:20" },
    },
  }),
  task({
    id: "F-95",
    title: "Кэш ответов каталога",
    step: "merge",
    status: "waiting",
    holder: "lead",
    branch: "granit/f-95-catalog-cache",
    updatedMinutes: 30,
    offers: "commit",
    rounds: { used: 1, max: 2 },
    reviewLog: f95Log,
    handoffs: path("F-95", "merge"),
    checks: gateChecks(
      "#518",
      "5e0c3b9",
      [
        attempt("#518", 2, "passed"),
        attempt("#518", 1, "failed", { superseded: true }),
        attempt("#517", 1, "passed", { refused: "run_head" }),
      ],
      [
        {
          name: "e2e-fork",
          status: "passed",
          detail: "прогон из форка",
          attempts: [attempt("#516", 1, "passed", { refused: "repository" })],
        },
      ],
    ),
    merge: {
      status: "ready",
      note: null,
      commit: null,
      target: "main",
      items: wholeItems(),
      members: [{ task: "F-95", items: itemsOf(memberItems, {}) }],
      approval: null,
    },
  }),
  task({
    id: "F-96",
    title: "Перенос заказов в схему v2",
    step: "merge",
    status: "waiting",
    holder: "lead",
    branch: "granit/f-96-orders-v2",
    updatedMinutes: 45,
    offers: "commit",
    rounds: { used: 2, max: 2 },
    request: { words: [], body: longBrief },
    handoffs: path("F-96", "merge"),
    checks: gateChecks("#509", "71aa0d5", [attempt("#509", 1, "failed")]),
    merge: allFailing,
  }),
  task({
    id: "F-97",
    title: "Схема v2: таблицы",
    step: "merge",
    status: "waiting",
    holder: "lead",
    branch: "granit/f-97-schema-tables",
    updatedMinutes: 50,
    offers: "commit",
    // Two required jobs, one without a result yet: the head is not green
    // (tasks.md 5.3). Its thread is empty, so the owner writes first.
    ci: "missing",
    handoffs: path("F-97", "merge"),
    // e2e ran only for a pull request, which its rule does not count.
    checks: {
      run: "#541",
      head: "c90e7d2",
      status: "missing",
      required: [
        { name: "gate", status: "passed", detail: "все задания прошли" },
        {
          name: "e2e",
          status: "missing",
          detail: "",
          pullRequestOnly: true,
        },
      ],
      items: [
        {
          name: "gate",
          status: "passed",
          detail: "все задания прошли",
          attempts: [attempt("#541", 1, "passed")],
        },
        {
          name: "e2e",
          status: "passed",
          detail: "e2e · pull_request",
          attempts: [attempt("#540", 1, "passed", { pullRequest: true })],
        },
      ],
    },
    merge: stack,
  }),
  task({
    id: "F-98",
    title: "Схема v2: перенос данных",
    step: "merge",
    status: "waiting",
    holder: "lead",
    branch: "granit/f-98-schema-data",
    stackedOn: "F-97",
    updatedMinutes: 48,
    offers: "commit",
    handoffs: path("F-98", "merge"),
    merge: stack,
  }),
  task({
    id: "F-103",
    title: "Ограничение размера тела запроса",
    step: "worker",
    status: "failed",
    holder: "w1",
    branch: "granit/f-103-body-limit",
    updatedMinutes: 35,
    offers: "commit",
    ci: "failed",
    handoffs: path("F-103", "worker", { worker: "w1" }),
    checks: gateChecks("#512", "0d4e8f1", [
      attempt("#512", 2, "failed"),
      attempt("#512", 1, "failed", { superseded: true }),
    ]),
  }),
  task({
    id: "F-99",
    title: "Заголовок X-Request-Id во всех ответах",
    step: "merge",
    status: "merged",
    holder: null,
    branch: "granit/f-99-request-id",
    updatedMinutes: 300,
    outcome: "merged",
    offers: "commit",
    handoffs: [
      ...path("F-99", "worker"),
      {
        at: "12:30",
        from: "w2",
        to: "w3",
        step: "worker",
        kind: "replace",
        cause: "limit",
        note: "Воркер 3 продолжил в той же папке",
      },
      {
        at: "13:10",
        from: "w3",
        to: "r1",
        step: "review",
        kind: "assign",
        note: "Готово к ревью",
      },
      {
        at: "13:40",
        from: "lead",
        to: null,
        step: "merge",
        kind: "merge",
        note: "Влито перемоткой",
      },
    ],
    merge: {
      status: "merged",
      note: null,
      commit: "a17c3e0",
      target: "main",
      items: wholeItems(),
      members: [{ task: "F-99", items: itemsOf(memberItems, {}) }],
      approval: null,
      method: "ff",
      commits: ["a17c3e0"],
    },
    close: closed({
      outcome: "merged",
      at: "сегодня, 13:40",
      commits: ["a17c3e0"],
      size: { files: 4, added: 61, deleted: 9 },
    }),
  }),
  task({
    id: "F-100",
    title: "Экспорт заказов в XML",
    step: "worker",
    status: "closed",
    holder: null,
    branch: "granit/f-100-xml-export",
    updatedMinutes: 900,
    outcome: "abandoned",
    offers: "commit",
    handoffs: [
      ...path("F-100", "worker"),
      {
        at: "16:02",
        from: "owner",
        to: null,
        step: "worker",
        kind: "close",
        note: "Клиенту XML больше не нужен",
      },
    ],
    close: closed({
      outcome: "abandoned",
      by: "owner",
      note: "Клиенту XML больше не нужен",
      gate: "none",
      firstGate: null,
      reviews: 0,
      verdict: null,
      accepted: null,
      commits: [],
      size: { files: 2, added: 30, deleted: 0 },
      missing: ["first_gate", "verdict", "accepted"],
    }),
  }),
  task({
    id: "F-101",
    title: "Старый поиск по артикулу",
    step: "review",
    status: "closed",
    holder: null,
    branch: "granit/f-101-sku-search",
    updatedMinutes: 1500,
    outcome: "superseded",
    offers: "commit",
    handoffs: path("F-101", "review"),
    close: closed({
      outcome: "superseded",
      supersededBy: "F-104",
      note: "Поиск переписан целиком в F-104",
      verdict: "changes",
      accepted: null,
      findings: { fixed: 1, backlog: 0, dropped: 0, open: 2 },
      serious: 2,
    }),
  }),
  task({
    id: "F-102",
    title: "Импорт заказов из старой учётной системы",
    step: "merge",
    status: "closed",
    holder: null,
    branch: null,
    updatedMinutes: 2900,
    outcome: "unknown",
    offers: "report",
    close: closed({
      outcome: "unknown",
      by: "owner",
      note: "Перенесено из прежнего трекера, история не сохранилась",
      gate: null,
      firstGate: null,
      reviews: null,
      verdict: null,
      accepted: null,
      serious: null,
      findings: null,
      rollback: 1,
      commits: ["4c81b2e", "9f03d77"],
      size: null,
      typed: ["commits", "rollback"],
      missing: [
        "gate",
        "first_gate",
        "reviews",
        "verdict",
        "accepted",
        "serious",
        "findings",
        "size",
      ],
    }),
  }),
];

// ---------------------------------------------------------------- 数据同步服务 (worst)

const syncRoot = "/home/user/project/.worktrees/shuju-tongbu-fuwu";

function syncAgent(
  id: string,
  name: string,
  role: Agent["role"],
  client: Agent["client"],
  model: string,
  account: string,
  state: Agent["state"],
  activity: string,
  taskId: string | null,
): Agent {
  return {
    id,
    name,
    role,
    client,
    model,
    account,
    state,
    stateMinutes: null,
    limitReset: null,
    taskId,
    activity,
    cwd: taskId
      ? `${syncRoot}/${taskId.toLowerCase()}`
      : "/home/user/project/数据同步服务",
    terminal: [],
    dialogue: [],
  };
}

const syncTopics = [
  "重试队列",
  "增量同步",
  "冲突合并",
  "时区转换",
  "批量导入",
  "断点续传",
  "签名校验",
  "限流",
  "死信队列",
  "数据校验",
];

/** A title of exactly 200 characters. */
const longTitle = (
  "同步服务在网络中断后重试时会重复写入同一批记录：需要按批次号去重，" +
  "在 PostgreSQL 与 ClickHouse 之间保持一致，并且在重试期间不阻塞新的增量同步任务，" +
  "同时为运维提供可以按项目、批次和时间范围筛选的重试日志与告警，避免夜间批量导入时产生重复的对账差异"
)
  .repeat(2)
  .slice(0, 200);

/** A finding of 4,000 characters, with a long path and an unbroken token. */
const longFinding = (
  "批次去重只看 batch_id，没有看 source_id：两个来源在同一毫秒产生相同的批次号时，第二个批次被当成重试丢掉。" +
  "复现：在 src/sync/dedupe/batch_identity_resolver_with_source_partitioning.rs:214 设置断点，" +
  "同时从 crm-eu-west-1 与 crm-ap-southeast-1 推送 batch_id=7f3a9c1e2b4d5f6a7b8c9d0e1f2a3b4c 的记录，" +
  "第二条记录不会写入，日志里也没有任何警告。修复需要把 source_id 加入唯一键，并迁移已有的 2.4 亿行。"
)
  .repeat(30)
  .slice(0, 4000);

const hundredMessages: TaskMessage[] = Array.from(
  { length: 100 },
  (_, index) => {
    const from = index % 2 === 0 ? "w1" : "r1";
    const to = index % 2 === 0 ? "r1" : "w1";
    const states = ["acked", "delivered", "queued", "failed"] as const;
    const state = states[index % 4] ?? "acked";
    return {
      id: `sync-m${String(index + 1)}`,
      at: `${String(8 + Math.floor(index / 12)).padStart(2, "0")}:${String((index * 5) % 60).padStart(2, "0")}`,
      from,
      to,
      kind: "note",
      text:
        index % 10 === 0
          ? `第 ${String(index / 10 + 1)} 轮：${longFinding.slice(0, 600)}`
          : `回复 #${String(index + 1)}：已在 src/sync/dedupe/batch_identity_resolver_with_source_partitioning.rs 修改，请复查。`,
      delivery: {
        state,
        reach: index % 3 === 0 ? "on_read" : "nudge",
        failed: state === "failed" ? "not_acknowledged" : null,
      },
    };
  },
);

const twentyRounds: ReviewLog = {
  maxRounds: 20,
  entries: Array.from({ length: 20 }, (_, index) => ({
    kind: "review" as const,
    id: `sync-r${String(index + 1)}`,
    round: index + 1,
    reviewer: index % 2 === 0 ? "r1" : "r2",
    makers: index % 2 === 0 ? ["anthropic" as const] : ["openai" as const],
    verdict: index === 19 ? ("approve" as const) : ("changes" as const),
    at: `${String(8 + Math.floor(index / 3)).padStart(2, "0")}:${String((index * 17) % 60).padStart(2, "0")}`,
    reportId: `sync-report-${String(index + 1)}`,
    coverage:
      index === 19
        ? { kind: "same" as const }
        : index % 5 === 4
          ? {
              kind: "carried" as const,
              commit: `c${String(index).padStart(6, "0")}`,
            }
          : {
              kind: "stale" as const,
              commit: `a${String(index).padStart(6, "0")}`,
            },
    sameMaker:
      index === 7
        ? "另一家厂商的账号额度已用完，本轮由同一厂商的模型复查，负责人已同意"
        : null,
    findingIds: [`B${String(index + 1)}`],
    unnamed:
      index % 4 === 0
        ? [
            "src/sync/dedupe/batch_identity_resolver_with_source_partitioning.rs",
          ]
        : [],
  })),
  findings: Array.from({ length: 20 }, (_, index) => ({
    id: `B${String(index + 1)}`,
    text: index === 0 ? longFinding : `第 ${String(index + 1)} 轮发现的问题。`,
    where:
      "src/sync/dedupe/batch_identity_resolver_with_source_partitioning.rs:214",
    severities:
      index === 0
        ? (Array.from({ length: 20 }, (_, round) =>
            round % 2 === 0 ? "blocking" : "minor",
          ) as ("blocking" | "minor")[])
        : ["blocking" as const],
    action:
      index === 0
        ? null
        : {
            action: "fixed" as const,
            ref: `f${String(index).padStart(6, "0")}`,
          },
  })),
};

const steps: TaskStep[] = ["pm", "lead", "worker", "review", "merge"];
const openStatuses = ["working", "waiting", "returned", "failed"] as const;

// With SYNC-300 below: 300 tasks, 40 of them open.
const syncTasks: Task[] = Array.from({ length: 299 }, (_, index) => {
  const key = `SYNC-${String(index + 1)}`;
  const topic = syncTopics[index % syncTopics.length] ?? "同步";
  const open = index >= 260;
  if (!open)
    return task({
      id: key,
      title: `${topic}：第 ${String(index + 1)} 项`,
      step: "merge",
      status: index % 7 === 0 ? "closed" : "merged",
      outcome: index % 7 === 0 ? "abandoned" : "merged",
      holder: null,
      branch: `修复/${key.toLowerCase()}`,
      updatedMinutes: 600 + index,
    });
  const step = steps[index % steps.length] ?? "worker";
  return task({
    id: key,
    title: `${topic}：第 ${String(index + 1)} 项`,
    step,
    status: openStatuses[index % openStatuses.length] ?? "working",
    holder: step === "worker" ? "w1" : step === "review" ? "r1" : "lead",
    branch: `修复/${key.toLowerCase()}`,
    updatedMinutes: 300 - index,
    rounds: { used: index % 3, max: 3 },
  });
});

/** The task with every long value. */
const syncWorst = task({
  id: "SYNC-300",
  title: longTitle,
  step: "merge",
  status: "owner",
  holder: "lead",
  branch:
    "修复/sync-300-batch-identity-resolver-with-source-partitioning-and-retry-dedupe",
  updatedMinutes: 1,
  offers: "commit",
  rounds: { used: 20, max: 20 },
  reviewLog: twentyRounds,
  request: {
    words: [
      {
        text: longTitle,
        at: "12 дек., 09:00",
        source: "与负责人的对话",
      },
    ],
    body: longFinding,
  },
  messages: [
    ...hundredMessages,
    {
      id: "sync-q1",
      at: "13:59",
      from: "lead",
      to: "owner",
      kind: "question",
      text: longFinding.slice(0, 900),
    },
  ],
  checks: gateChecks(
    "#90210",
    "f00dbabe",
    Array.from({ length: 12 }, (_, index) =>
      attempt("#90210", 12 - index, index === 0 ? "passed" : "failed", {
        superseded: index > 0,
      }),
    ),
  ),
  merge: {
    ...allFailing,
    members: [
      {
        task: "SYNC-300",
        items: allFailing.members?.[0]?.items ?? [],
      },
      {
        task: "SYNC-299",
        items: itemsOf(memberItems, { review_approved: ["pending", "none"] }),
      },
    ],
  },
});

export const syncTeam: Team = {
  agents: [
    syncAgent(
      "pm",
      "ПМ",
      "pm",
      "claude",
      "Opus 5.5",
      "claude-1",
      "waiting",
      "等待负责人的回答",
      null,
    ),
    syncAgent(
      "lead",
      "Лид",
      "lead",
      "claude",
      "Opus 5.5",
      "claude-1",
      "working",
      "检查合并条件",
      "SYNC-300",
    ),
    syncAgent(
      "w1",
      "Воркер 1",
      "worker",
      "codex",
      "GPT-6.2",
      "codex-1",
      "working",
      "修改批次去重",
      "SYNC-300",
    ),
    syncAgent(
      "r1",
      "Ревьюер 1",
      "reviewer",
      "claude",
      "Opus 5.5",
      "claude-1",
      "waiting",
      "等待下一轮",
      null,
    ),
    syncAgent(
      "r2",
      "Ревьюер 2",
      "reviewer",
      "codex",
      "GPT-6.2",
      "codex-1",
      "waiting",
      "等待下一轮",
      null,
    ),
  ],
  tasks: [syncWorst, ...syncTasks],
  models: {
    claude: ["Opus 5.5", "Sonnet 5.5", "Haiku 5.5"],
    codex: ["GPT-6.2", "GPT-6.2 mini"],
    antigravity: ["Gemini Pro", "Gemini Flash"],
    qwen: ["Qwen3 Coder", "Qwen3 Coder Flash"],
  },
  accounts: [
    { name: "claude-1", client: "claude", fiveHour: 91, week: 77 },
    { name: "codex-1", client: "codex", fiveHour: 74, week: 98 },
  ],
  questions: [
    {
      id: "sync-q1",
      taskId: "SYNC-300",
      from: "lead",
      text: longFinding.slice(0, 900),
      at: "13:59",
      minutes: 1,
    },
  ],
};
