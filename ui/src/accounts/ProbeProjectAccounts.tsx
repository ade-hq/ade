// ADE-946, frames only: a throwaway drawing of the one block, on a probe branch.
// The page's shell, ring, menu, mark, buttons and tokens are the product's own; the data is made up.
import { For, Show, createSignal, onSettled } from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { ringLevel } from "../overview/limit-rings";
import { LimitRing } from "../overview/LimitRing";
import { MoreMenu } from "../shell/MoreMenu";
import { language } from "../strings";
import "../overview/overview.css";
import "./probe-project-accounts.css";

const ru = {
  title: "На каких аккаунтах работает проект",
  template: "На каких аккаунтах работают новые проекты",
  lead: "adehq запускает агентов этого проекта только на этих аккаунтах.",
  nowLead:
    "Здесь видно, где запускаются агенты проекта и сколько там осталось.",
  templateLead:
    "Новый проект начнёт с этого выбора. Проекты, которые уже есть, не изменятся.",
  all: "На всех подключённых подписках",
  allHint: "И на тех, что вы подключите потом. Платные ключи сюда не входят.",
  chosen: "Только на выбранных",
  chosenHint: "Отметьте нужные и расставьте по порядку.",
  pick: "adehq выбирает модель под задачу и берёт первый сверху аккаунт, где она есть и остался лимит.",
  move: "Когда лимит кончится, продолжать на другой подписке",
  moveHint:
    "Доплат не будет. Если свободна только подписка другой программы, агент начнёт там новую сессию и получит записи о прошлой.",
  moveOff: "Сейчас выключено: агент останавливается и ждёт сброса.",
  left: "Осталось",
  reading: "читаю…",
  week: "Неделя",
  five: "5 ч",
  part: (n: number) => `Проект потратил ${n} % недели`,
  partOf: (n: number, of: number) =>
    `Проект потратил ${n} % недели, предел ${of}\u00a0%`,
  never: "Проект не работал на нём за последние 30 дней",
  working: (names: string) => `Работают: ${names}`,
  spare: "Запасной",
  spareNote: "Берётся, когда на остальных отмеченных нет места.",
  setLimit: "Задать предел",
  up: "Выше",
  down: "Ниже",
  makeSpare: "Сделать запасным",
  actions: "Действия с аккаунтом",
  drag: "Перетащить",
  unread:
    "Не удалось прочитать лимиты. Пока остаток неизвестен, adehq берёт другие аккаунты.",
  again: "Прочитать снова",
  held: "На паузе до 28 декабря, 09:00. До этого adehq его не берёт.",
  overage:
    "adehq не берёт его сам: не проверено, возможна ли здесь доплата после лимита.",
  few: (n: number, of: number) =>
    `adehq сам выбирает только ${n} из ${of} аккаунтов. На остальных не проверено, возможна ли доплата после лимита.`,
  none1:
    "Не проверено, возможна ли на этом аккаунте доплата после лимита. Агентов запускать можно, а сам adehq его пока не выбирает.",
  nowhere:
    "Перейти пока некуда: другого проверенного аккаунта нет. Когда лимит кончится, агент остановится и подождёт сброса.",
  showAll: (n: number) => `Показать все (${n})`,
  showLess: "Показать только нужные",
  askTitle: "Возможна ли доплата после лимита?",
  askLead:
    "Загляните в настройки каждого аккаунта. Если доплаты нет, adehq сможет сам запускать на нём агентов. Если есть или вы не уверены, будет запускать только по вашей просьбе.",
  askNo: "Доплаты нет",
  askYes: "Возможна",
  askSkip: "Не проверено",
  whereClaude:
    "claude.ai, Settings, Usage: раздел Usage credits должен быть выключен.",
  whereCodex:
    "chatgpt.com, Settings, Usage: на балансе нет кредитов, автопополнение выключено.",
  whereAgy: "В Antigravity команда /settings: поле Use AI Credits выключено.",
  askSave: "Сохранить ответы",
  askLater: "Не сейчас",
  and: (names: string, n: number) => `${names} и ещё ${n}`,
  overageLink: "Проверить",
  unmeasured:
    "adehq не видит, сколько здесь осталось, и сам этот аккаунт не берёт.",
  key: "Платный ключ. Здесь платят за каждый запрос, поэтому во «все подписки» он не входит.",
  keyAdd: "Добавить платный ключ",
  keyHint:
    "За работу на ключе платят отдельно. Во «все подписки» он не входит, его отмечают здесь вручную.",
  outside: "Платные ключи",
  limitWeek: "За неделю этот проект потратит здесь не больше",
  limitFive: "За 5 часов не больше",
  limitNote:
    "На пределе новые агенты здесь не запустятся, а работающие закончат ход. Другие проекты продолжат работать.",
  dropLimit: "Убрать предел",
  save: "Сохранить",
  cancel: "Отмена",
  stops: (names: string) => `Остановятся в конце хода: ${names}.`,
  moves: (names: string) =>
    `Закончат ход и перейдут на другой отмеченный аккаунт: ${names}. Если места нет, остановятся.`,
  why: "Их аккаунт «Codex, второй» больше не отмечен.",
  saved:
    "Сохранено. Форма заказа перейдёт на другой аккаунт, когда закончит ход.",
  savedAll: "Сохранено. Проект работает на всех подключённых подписках.",
  saving: "Сохраняю…",
  failed: "Не удалось сохранить. Всё осталось как было, ваши правки на месте.",
  capEnds:
    "Предел 50 % на каждом аккаунте перестанет действовать. Чтобы сохранить его, выберите «Только на выбранных».",
  retry: "Повторить",
  now: "Сейчас агент запускается на аккаунте, где работал в прошлый раз, а новый на аккаунте по умолчанию для своей программы. Если лимит кончился, агент ждёт сброса.",
  toAll: "Перейти на все подписки",
  toChosen: "Выбрать аккаунты",
  toAllNote:
    "После перехода adehq сам выберет программу, модель и аккаунт с остатком для запусков, где вы их не назвали, и продолжит работу на другой подписке, когда лимит кончится.",
  conflict:
    "Выбор изменили в другом окне. Покажем новый, а ваши правки не сохранятся.",
  reload: "Показать новый",
  pm: "ПМ",
  lead1: "Лид",
  check: "Проверка оплаты",
  form: "Форма заказа",
  mail: "Письма клиентам",
  refund: "Возвраты",
  a1: "Claude, основной",
  a2: "Codex, первый",
  a3: "Claude, ночной",
  a4: "Codex, второй",
  a5: "Antigravity",
  a6: "Claude, новый",
  a7: "Codex, третий",
  a8: "Claude, отпускной",
  k: "Codex по ключу",
};
type Words = typeof ru;
const en: Words = {
  title: "Accounts this project works on",
  template: "Accounts new projects work on",
  lead: "adehq starts this project's agents on these accounts only.",
  nowLead:
    "This is where the project's agents start and how much is left there.",
  templateLead:
    "A new project starts with this choice. Projects you already have do not change.",
  all: "All connected subscriptions",
  allHint: "Including ones you connect later. Paid keys are not part of this.",
  chosen: "Only the ones I choose",
  chosenHint: "Tick the ones you want and put them in order.",
  pick: "adehq picks a model for the task, then the first account from the top that has that model and some limit left.",
  move: "When a limit runs out, continue on another subscription",
  moveHint:
    "No extra charges. If only a subscription of another program is free, the agent starts a new session there and gets the notes of the old one.",
  moveOff: "Off now: the agent stops and waits for the reset.",
  left: "Left",
  reading: "reading…",
  week: "Week",
  five: "5 h",
  part: (n) => `This project used ${n}% of the week`,
  partOf: (n, of) => `This project used ${n}% of the week, the limit is ${of}%`,
  never: "This project has not worked on it in the last 30 days",
  working: (names) => `Working: ${names}`,
  spare: "Spare",
  spareNote: "Used when the other ticked accounts have no room.",
  setLimit: "Set a limit",
  up: "Move up",
  down: "Move down",
  makeSpare: "Make it a spare",
  actions: "Account actions",
  drag: "Drag",
  unread:
    "Could not read the limits. Until adehq knows what is left, it uses other accounts.",
  again: "Read again",
  held: "On hold until 28 December, 09:00. adehq does not use it before then.",
  overage:
    "adehq does not pick it by itself: nobody has checked whether it can charge extra after the limit.",
  few: (n, of) =>
    `adehq picks only ${n} of ${of} accounts by itself. Nobody has checked whether the others can charge extra after the limit.`,
  none1:
    "Nobody has checked whether this account can charge extra after the limit. Agents can start on it, but adehq does not pick it by itself yet.",
  nowhere:
    "There is nowhere to continue yet: no other account has been checked. When the limit runs out, the agent stops and waits for the reset.",
  showAll: (n) => `Show all (${n})`,
  showLess: "Show only the ones that matter now",
  askTitle: "Can it charge extra after the limit?",
  askLead:
    "Look in the settings of each account. Where nothing extra can be charged, adehq can start agents by itself. Where it can, or you are not sure, it starts them only when you ask.",
  askNo: "No extra charges",
  askYes: "It can",
  askSkip: "Not checked",
  whereClaude:
    "claude.ai, Settings, Usage: the Usage credits section must be off.",
  whereCodex:
    "chatgpt.com, Settings, Usage: no credits on the balance, automatic reload off.",
  whereAgy: "In Antigravity, the /settings command: Use AI Credits is off.",
  askSave: "Save the answers",
  askLater: "Not now",
  and: (names, n) => `${names} and ${n} more`,
  overageLink: "Check",
  unmeasured:
    "adehq cannot see what is left here and does not pick this account by itself.",
  key: "Paid key. Every request here costs money, so it is not part of “all subscriptions”.",
  keyAdd: "Add a paid key",
  keyHint:
    "Work on a key is paid for separately. It is not part of “all subscriptions”; you tick it here by hand.",
  outside: "Paid keys",
  limitWeek: "In a week this project may use here at most",
  limitFive: "In 5 hours at most",
  limitNote:
    "At the limit no new agents start here, and working ones finish their turn. Other projects go on.",
  dropLimit: "Remove the limit",
  save: "Save",
  cancel: "Cancel",
  stops: (names) => `Will stop at the end of their turn: ${names}.`,
  moves: (names) =>
    `Will finish their turn and move to another ticked account: ${names}. With no room there, they stop.`,
  why: "Their account “Codex, second” is no longer ticked.",
  saved:
    "Saved. Order form will move to another account when it finishes its turn.",
  savedAll: "Saved. The project works on all connected subscriptions.",
  saving: "Saving…",
  failed: "Could not save. Nothing has changed, and your edits are still here.",
  capEnds:
    "The 50% limit on every account will stop working. To keep it, choose “Only the ones I choose”.",
  retry: "Try again",
  now: "Now an agent starts on the account it used last time, and a new one on the default account of its program. When the limit runs out, the agent waits for the reset.",
  toAll: "Switch to all subscriptions",
  toChosen: "Choose accounts",
  toAllNote:
    "After the switch adehq itself picks the program, the model and an account with some limit left for starts where you name none, and continues on another subscription when a limit runs out.",
  conflict:
    "The choice was changed in another window. We will show the new one, and your edits will not be saved.",
  reload: "Show the new one",
  pm: "PM",
  lead1: "Lead",
  check: "Payment check",
  form: "Order form",
  mail: "Customer emails",
  refund: "Refunds",
  a1: "Claude, main",
  a2: "Codex, first",
  a3: "Claude, night",
  a4: "Codex, second",
  a5: "Antigravity",
  a6: "Claude, new",
  a7: "Codex, third",
  a8: "Claude, holiday",
  k: "Codex by key",
};
const w: Words = language() === "ru" ? ru : en;

interface Row {
  id: string;
  name: string;
  client: Common_AccountClient;
  /** Used percent and hours to the reset: five hours, then the week. */
  five?: [number, number];
  week?: [number, number];
  part?: number;
  cap?: number;
  work?: string[];
  note?: string;
  act?: string;
  paid?: boolean;
  noPart?: boolean;
}
const a1: Row = {
  id: "a1",
  name: w.a1,
  client: "claude_code",
  five: [37, 2.8],
  week: [61, 76],
  part: 17,
  work: [w.pm, w.lead1],
};
const a2: Row = {
  id: "a2",
  name: w.a2,
  client: "codex",
  five: [12, 4.1],
  week: [44, 98],
  part: 24,
  work: [w.check],
};
const a3: Row = {
  id: "a3",
  name: w.a3,
  client: "claude_code",
  five: [0, 4.9],
  week: [8, 140],
};
const a4: Row = {
  id: "a4",
  name: w.a4,
  client: "codex",
  five: [93, 1.2],
  week: [72, 50],
  part: 6,
  work: [w.form],
};
const a4idle: Row = { ...a4, work: [] };
const a5: Row = {
  id: "a5",
  name: w.a5,
  client: "antigravity",
  week: [20, 120],
  part: 1,
};
const a6: Row = {
  id: "a6",
  name: w.a6,
  client: "claude_code",
  five: [4, 3.3],
  week: [15, 110],
  note: w.overage,
};
const a7: Row = {
  id: "a7",
  name: w.a7,
  client: "codex",
  week: [2, 150],
};
const a8: Row = {
  id: "a8",
  name: w.a8,
  client: "claude_code",
  five: [0, 4],
  week: [30, 60],
  part: 3,
  note: w.held,
};
const key: Row = {
  id: "k",
  name: w.k,
  client: "codex",
  note: w.key,
  paid: true,
  noPart: true,
};
const bad: Row = {
  id: "a2",
  name: w.a2,
  client: "codex",
  note: w.unread,
  act: w.again,
  part: 24,
  work: [w.check],
};

type Mode = "all" | "chosen" | "now";
interface Scene {
  mode: Mode;
  rows: Row[];
  ticked?: string[];
  spare?: string[];
  open?: string;
  out?: Row[];
  dirty?: boolean;
  stops?: "move" | "stop";
  off?: boolean;
  saved?: string;
  saving?: boolean;
  failed?: boolean;
  capEnds?: boolean;
  conflict?: boolean;
  template?: boolean;
  /** How many of the subscriptions adehq may pick by itself. */
  checked?: number;
  /** The rows shown first in «На всех»; the rest stand behind a button. */
  short?: string[];
  nowhere?: boolean;
  ask?: boolean;
  people?: string;
}
const three = ["a1", "a2", "a3"];
const eight = [a1, a2, a3, a4, a5, { ...a6, note: undefined }, a7, a8].map(
  (row) => (row === a2 || row === a8 ? row : { ...row, note: w.overage }),
);
const scenes: Record<string, Scene> = {
  now: { mode: "now", rows: [a1, a2, a3, a4], out: [key] },
  all: { mode: "all", rows: [a1, a2, a3, a4], out: [key] },
  chosen: { mode: "chosen", rows: [a1, a2, a3, a4idle, key], ticked: three },
  spare: {
    mode: "chosen",
    rows: [a1, a2, a3, a4idle, key],
    ticked: three,
    spare: ["a3"],
  },
  limit: {
    mode: "chosen",
    rows: [a1, { ...a2, cap: 50 }, a3, a4idle],
    ticked: three,
    open: "a2",
    dirty: true,
  },
  unread: { mode: "chosen", rows: [a1, bad, a3, a4idle], ticked: three },
  never: {
    mode: "chosen",
    rows: [a3, a1, { ...a2, work: [] }],
    ticked: ["a3", "a1"],
  },
  eight: {
    mode: "all",
    rows: eight,
    out: [key],
    checked: 1,
    short: ["a1", "a2", "a4", "a8"],
    nowhere: true,
  },
  eightopen: {
    mode: "all",
    rows: eight,
    out: [key],
    checked: 1,
    nowhere: true,
  },
  check: { mode: "all", rows: eight, out: [key], checked: 1, ask: true },
  eightchosen: {
    mode: "chosen",
    rows: [
      ...eight.filter((row) => row !== eight[2]).slice(0, 3),
      ...eight.filter((row) => row === eight[2]),
      ...eight.slice(4),
      key,
    ],
    ticked: ["a1", "a2", "a4"],
    checked: 1,
    nowhere: true,
  },
  single: {
    mode: "all",
    rows: [{ ...a6, work: [w.pm], part: 2, note: undefined }],
    checked: 0,
    nowhere: true,
  },
  moves: {
    mode: "chosen",
    rows: [
      a1,
      a2,
      a3,
      { ...a4, work: [w.and([w.form, w.mail, w.refund].join(", "), 2)] },
    ],
    ticked: three,
    dirty: true,
    stops: "move",
    people: w.and([w.form, w.mail, w.refund].join(", "), 2),
  },
  stops: {
    mode: "chosen",
    rows: [a1, a2, a3, a4],
    ticked: three,
    dirty: true,
    stops: "stop",
    off: true,
  },
  saved: {
    mode: "chosen",
    rows: [a1, a2, a3, a4],
    ticked: three,
    saved: w.saved,
  },
  saving: {
    mode: "chosen",
    rows: [a1, a2, a3, a4],
    ticked: three,
    dirty: true,
    stops: "move",
    saving: true,
  },
  failed: {
    mode: "chosen",
    rows: [a1, a2, a3, a4],
    ticked: three,
    dirty: true,
    stops: "move",
    failed: true,
  },
  toall: {
    mode: "all",
    rows: [a1, a2, a3, a4],
    out: [key],
    dirty: true,
    capEnds: true,
  },
  toallsaved: {
    mode: "all",
    rows: [a1, a2, a3, a4],
    out: [key],
    saved: w.savedAll,
  },
  conflict: {
    mode: "chosen",
    rows: [a1, a2, a3, a4],
    ticked: three,
    dirty: true,
    conflict: true,
  },
  template: { mode: "all", rows: [], template: true },
  templatechosen: {
    mode: "chosen",
    rows: [a1, a2, a3, a4].map((row) => ({ ...row, noPart: true, work: [] })),
    ticked: ["a1", "a2"],
    template: true,
  },
};

/** What is left, in the ring of the product, coloured by what is used. */
function Left(props: { name: string; used: number; hours: number }) {
  const at = new Date(Date.now() + props.hours * 3_600_000).toISOString();
  return (
    <LimitRing
      name={props.name}
      percent={100 - props.used}
      level={ringLevel(false, props.used)}
      reached={false}
      resetsAt={at}
      note={null}
      end={null}
    />
  );
}

/** Stands in for ProjectLimitRow of ADE-938, in the shape agreed with it. */
function AccountRow(props: { row: Row; scene: Scene; index: number }) {
  const [row, scene] = [props.row, props.scene];
  const choosing = scene.mode === "chosen";
  const ticked = choosing && !!scene.ticked?.includes(row.id);
  const spare = !!scene.spare?.includes(row.id);
  return (
    <li class="probe-row">
      <Show when={choosing}>
        <span class="probe-before">
          <input type="checkbox" checked={ticked} aria-label={row.name} />
          <span class="probe-grip" aria-hidden="true">
            {ticked ? "⠿" : ""}
          </span>
        </span>
      </Show>
      <div class="probe-main">
        <div class="probe-name">
          <ClientMark client={row.client} />
          <strong>{row.name}</strong>
          <Show when={spare}>
            <span class="ov-badge">{w.spare}</span>
          </Show>
        </div>
        <Show when={row.week}>
          {(week) => (
            <div class="probe-left">
              <span class="muted">{w.left}</span>
              <div class="ov-limit-windows">
                <Show when={row.five}>
                  {(five) => (
                    <Left name={w.five} used={five()[0]} hours={five()[1]} />
                  )}
                </Show>
                <Left name={w.week} used={week()[0]} hours={week()[1]} />
              </div>
            </div>
          )}
        </Show>
        <Show when={row.note}>
          <p class="probe-note">
            {row.note}{" "}
            <Show when={row.act}>
              <button type="button" class="link-button">
                {row.act}
              </button>
            </Show>
          </p>
        </Show>
        <Show when={spare}>
          <p class="muted">{w.spareNote}</p>
        </Show>
        <Show when={!row.noPart}>
          <p class="muted">
            {row.part === undefined
              ? w.never
              : row.cap
                ? w.partOf(row.part, row.cap)
                : w.part(row.part)}
          </p>
        </Show>
        <Show when={row.work?.length}>
          <p>{w.working((row.work ?? []).join(", "))}</p>
        </Show>
        <Show when={scene.open === row.id}>
          <div class="probe-limit">
            <label>
              {w.limitWeek}
              <span>
                <input type="number" min="0" max="100" value="50" /> %
              </span>
            </label>
            <label>
              {w.limitFive}
              <span>
                <input type="number" min="0" max="100" value="" /> %
              </span>
            </label>
            <p class="muted">{w.limitNote}</p>
            <button type="button" class="ov-button quiet">
              {w.dropLimit}
            </button>
          </div>
        </Show>
      </div>
      <Show when={ticked}>
        <span class="probe-after">
          <Show when={scene.open !== row.id}>
            <button type="button" class="ov-button quiet">
              {w.setLimit}
            </button>
          </Show>
          <MoreMenu label={`${w.actions} · ${row.name}`}>
            <button type="button">{w.up}</button>
            <button type="button">{w.down}</button>
            <button type="button">{w.makeSpare}</button>
          </MoreMenu>
        </span>
      </Show>
    </li>
  );
}

export function ProbeProjectAccounts() {
  const name = (window as unknown as { ADE_PROBE?: string }).ADE_PROBE ?? "all";
  const scene = scenes[name] ?? scenes.all!;
  const [mode] = createSignal<Mode>(scene.mode);
  const people = scene.people ?? w.form;
  const [whole, setWhole] = createSignal(!scene.short);
  const rows = () =>
    whole()
      ? scene.rows
      : scene.rows.filter((row) => scene.short?.includes(row.id));
  let dialog: HTMLDialogElement | undefined;
  onSettled(() => {
    if (scene.ask) dialog?.showModal();
  });
  return (
    <section class="settings-section probe-accounts" data-scene={name}>
      <h4>{scene.template ? w.template : w.title}</h4>
      <p class="muted">
        {scene.template
          ? w.templateLead
          : scene.mode === "now"
            ? w.nowLead
            : w.lead}
      </p>
      <Show
        when={mode() !== "now"}
        fallback={
          <div class="probe-now">
            <p>{w.now}</p>
            <div class="probe-buttons">
              <button type="button" class="ov-button primary">
                {w.toAll}
              </button>
              <button type="button" class="ov-button quiet">
                {w.toChosen}
              </button>
            </div>
            <p class="muted">{w.toAllNote}</p>
          </div>
        }
      >
        <div class="probe-modes" role="radiogroup">
          <For each={["all", "chosen"] as const}>
            {(one) => (
              <label class="probe-mode">
                <input type="radio" name="probe" checked={mode() === one} />
                <span>
                  <span>{one === "all" ? w.all : w.chosen}</span>
                  <span class="muted">
                    {one === "all" ? w.allHint : w.chosenHint}
                  </span>
                </span>
              </label>
            )}
          </For>
        </div>
        <label class="settings-switch">
          <span class="settings-switch-text">
            <span>{w.move}</span>
            <span class="muted">
              {scene.off ? w.moveOff : scene.nowhere ? w.nowhere : w.moveHint}
            </span>
          </span>
          <input type="checkbox" role="switch" checked={!scene.off} />
        </label>
      </Show>
      <Show when={scene.checked !== undefined}>
        <div class="probe-few" role="status">
          <p>
            {scene.checked
              ? w.few(
                  scene.checked,
                  scene.rows.filter((row) => !row.paid).length,
                )
              : w.none1}
          </p>
          <button type="button" class="ov-button">
            {w.overageLink}
          </button>
        </div>
      </Show>
      <Show when={scene.rows.length}>
        <ul class="probe-list">
          <For each={rows()}>
            {(row, index) => (
              <AccountRow row={row} scene={scene} index={index()} />
            )}
          </For>
        </ul>
      </Show>
      <Show when={scene.short}>
        <button
          type="button"
          class="ov-button quiet"
          aria-expanded={whole() ? "true" : "false"}
          onClick={() => setWhole(!whole())}
        >
          {whole() ? w.showLess : w.showAll(scene.rows.length)}
        </button>
      </Show>
      <Show when={mode() !== "now"}>
        <p class="muted">{w.pick}</p>
      </Show>
      <Show when={scene.out}>
        {(out) => (
          <div class="probe-out">
            <h5>{w.outside}</h5>
            <ul class="probe-list">
              <For each={out()}>
                {(row) => (
                  <AccountRow
                    row={row}
                    scene={{ ...scene, mode: "all" }}
                    index={0}
                  />
                )}
              </For>
            </ul>
          </div>
        )}
      </Show>
      <Show when={scene.dirty}>
        <div class="probe-bar">
          <Show when={scene.stops}>
            <div class="probe-warning" role="status">
              <strong>
                {scene.stops === "move" ? w.moves(people) : w.stops(people)}
              </strong>
              <p>{w.why}</p>
            </div>
          </Show>
          <Show when={scene.conflict}>
            <div class="probe-warning" role="alert">
              <p>{w.conflict}</p>
              <button type="button" class="ov-button quiet">
                {w.reload}
              </button>
            </div>
          </Show>
          <Show when={scene.capEnds}>
            <div class="probe-warning" role="status">
              <p>{w.capEnds}</p>
            </div>
          </Show>
          <Show when={scene.failed}>
            <div class="probe-warning" role="alert">
              <strong>{w.failed}</strong>
            </div>
          </Show>
          <Show when={scene.dirty}>
            <div class="probe-buttons">
              <button
                type="button"
                class="ov-button primary"
                disabled={scene.conflict || scene.saving}
              >
                {scene.saving ? w.saving : scene.failed ? w.retry : w.save}
              </button>
              <button type="button" class="ov-button quiet">
                {w.cancel}
              </button>
            </div>
          </Show>
        </div>
      </Show>
      <Show when={scene.saved}>
        <p role="status">{scene.saved}</p>
      </Show>
      <Show when={scene.ask}>
        <dialog ref={(node) => (dialog = node)} class="core-dialog probe-ask">
          <h2>{w.askTitle}</h2>
          <p class="muted">{w.askLead}</p>
          <For
            each={
              [
                ["claude_code", "Claude Code", w.whereClaude],
                ["codex", "Codex", w.whereCodex],
                ["antigravity", "Antigravity", w.whereAgy],
              ] as const
            }
          >
            {([client, program, where]) => (
              <section>
                <h3>
                  <ClientMark client={client} /> {program}
                </h3>
                <p class="muted">{where}</p>
                <For each={scene.rows.filter((row) => row.client === client)}>
                  {(row) => (
                    <fieldset>
                      <legend>{row.name}</legend>
                      <For each={["askNo", "askYes", "askSkip"] as const}>
                        {(one) => (
                          <label>
                            <input
                              type="radio"
                              name={`ask-${row.id}`}
                              checked={
                                one === (row.id === "a2" ? "askNo" : "askSkip")
                              }
                            />
                            {w[one]}
                          </label>
                        )}
                      </For>
                    </fieldset>
                  )}
                </For>
              </section>
            )}
          </For>
          <div class="probe-buttons probe-ask-actions">
            <button type="button" class="ov-button primary">
              {w.askSave}
            </button>
            <button type="button" class="ov-button quiet">
              {w.askLater}
            </button>
          </div>
        </dialog>
      </Show>
    </section>
  );
}
