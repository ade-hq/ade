// ADE-523: what went up to the owner because nobody answered or read it
// (docs/contracts/tasks.md 3.6), for the fake core of control-core.ts.
import type {
  Common_AdapterRole,
  Common_TaskDetail,
  Common_TaskMail,
} from "../../src/ipc/wire.generated";
import { ago, leadRole, roles, teamId, workerRole } from "./control-core";
import { everythingWaits, nothingWaits, storeId } from "./waiting-core";

const uuid = (n: number) =>
  `01a254bc-f780-7523-8523-${String(n).padStart(11, "0")}0`;

export const pmRole = uuid(1);
/** The lead was asked and no PM stood between, then the lead and the PM. */
export const leadSilent = uuid(20);
export const bothSilent = uuid(21);
/** An older and a newer one than both, for a list longer than its preview. */
export const oldestQuestion = uuid(19);
export const newestQuestion = uuid(22);
export const cardTask = uuid(30);
export const storeTask = uuid(31);
export const nightSession = "night-review";
/** As the core names the row of a session: its project and its name. */
export const nightRow = `${storeId}:${nightSession}`;

const lead = roles.find(({ id }) => id === leadRole)!;
const pm: Common_AdapterRole = {
  ...lead,
  id: pmRole,
  key: "pm",
  title: "ПМ",
  control: {
    set: "pm",
    started_by: { kind: "owner" },
    keep: null,
    launch: null,
  },
};

const base = everythingWaits().waiting.tasks[0]!;
const task = (
  id: string,
  project_id: string,
  key: string,
  title: string,
): Common_TaskDetail => ({
  ...base,
  id,
  project_id,
  key,
  title,
  body: title,
  step: "worker",
  ci: "missing",
});

/** A message to one who did not take it up, and since when the owner has it. */
const wentUp = (
  id: string,
  fields: Pick<Common_TaskMail, "project_id" | "task_id" | "to" | "text"> &
    Partial<Common_TaskMail>,
  sent: number,
  raised: number,
  asked?: string,
): Common_TaskMail => ({
  id,
  origin: { installation_id: uuid(2) },
  from: { kind: "role", role_id: workerRole },
  kind: "question",
  notice: null,
  reply_to: null,
  sent_at: ago(sent),
  raised: { to: "owner", at: ago(raised), ...(asked ? { pm: asked } : {}) },
  delivery: {
    state: "acked",
    reach: "on_read",
    deliveries: 1,
    delivered_at: ago(sent),
    acked_at: ago(sent),
    nudge: null,
    failed: null,
  },
  ...fields,
});

/** `count` events of one reader, the newest first as the core lists them. */
const events = (
  first: number,
  count: number,
  fields: Pick<Common_TaskMail, "project_id" | "task_id" | "to">,
  raised: number,
) =>
  Array.from({ length: count }, (_, index) =>
    wentUp(
      uuid(first + index),
      {
        ...fields,
        from: { kind: "core" },
        kind: "notice",
        notice: {
          event: "hand_in",
          n: 4,
          assignment_id: uuid(3),
          receipt_id: null,
        },
        text: "The work was handed in.",
      },
      raised + 30 + (count - index),
      raised,
    ),
  );

const toLead = (id: string, text: string, sent: number, raised: number) =>
  wentUp(
    id,
    {
      project_id: teamId,
      task_id: cardTask,
      to: { kind: "role", role_id: leadRole },
      text,
    },
    sent,
    raised,
  );

/** Three questions of one project, and a newer one that comes later. */
export const manyQuestions = () => {
  const setup = nobodyAnswers();
  setup.waiting.questions.push(
    toLead(oldestQuestion, "Какой адрес у тестового шлюза?", 11 * 60, 10 * 60),
  );
  setup.waiting.later = [
    toLead(newestQuestion, "Нужен ли второй способ оплаты?", 16, 1),
  ];
  return setup;
};

/** Both events of the lead, who has no tab. */
export const leadEvents = [uuid(50), uuid(51)] as const;

/** Two questions and three roles or sessions that do not read, in two projects. */
export const nobodyAnswers = () => {
  const setup = nothingWaits();
  const questions = [
    wentUp(
      bothSilent,
      {
        project_id: teamId,
        task_id: cardTask,
        to: { kind: "role", role_id: leadRole },
        text: "Какой срок возврата указать на странице оплаты: 14 или 30 дней?",
      },
      45,
      12,
      pmRole,
    ),
    wentUp(
      leadSilent,
      {
        project_id: teamId,
        task_id: cardTask,
        to: { kind: "role", role_id: leadRole },
        text: "Нужна ли проверка срока карты до отправки формы?",
      },
      9 * 60 + 20,
      9 * 60,
    ),
  ];
  setup.waiting.questions = questions;
  setup.waiting.thread = questions;
  setup.waiting.unread = [
    ...events(
      40,
      3,
      {
        project_id: teamId,
        task_id: cardTask,
        to: { kind: "role", role_id: workerRole },
      },
      25,
    ),
    ...events(
      50,
      2,
      {
        project_id: teamId,
        task_id: cardTask,
        to: { kind: "role", role_id: leadRole },
      },
      18,
    ),
    ...events(
      60,
      1,
      {
        project_id: storeId,
        task_id: storeTask,
        to: { kind: "cli", session: nightSession },
      },
      7,
    ),
  ];
  setup.waiting.tasks = [
    task(cardTask, teamId, "PAY-12", "Форма оплаты картой"),
    task(storeTask, storeId, "SHOP-4", "Печать накладных"),
  ];
  return { ...setup, roles: [...roles, pm] };
};
