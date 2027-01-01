// ADE-694: a core that knows how strictly agents work (strictness.md 4 and 8),
// for the fake core of control-core.ts. It adds the feature to the welcome,
// answers `strictness.get` and `strictness.set` itself and passes the rest on.
import type { Page } from "@playwright/test";
import type {
  Common_Account,
  Common_StrictnessStep,
  Common_TaskDetail,
  Common_TaskSummary,
  Common_strictness_get_result,
  Common_task_update_args,
} from "../../src/ipc/wire.generated";

type Steps = {
  read: Common_strictness_get_result;
  /** What `strictness.get` answers for these projects, instead of `read`. */
  others: Record<string, Common_strictness_get_result>;
  /** The projects whose steps the page read, in order. */
  asked: string[];
  /** Once set, the open tasks of every project, instead of the fake core's. */
  tasks?: Common_TaskSummary[];
  reviewTask?: Common_TaskDetail;
  grants: NonNullable<Common_task_update_args["allow_review_round"]>[];
  /** The branches that Git finds. */
  known: string[];
  /** What the page asked to set, in order. */
  set: { branch?: string; step: Common_StrictnessStep | null }[];
  /** What the page asked to set for a task, in order. */
  taskSet: { task_id: string; step: Common_StrictnessStep | null }[];
  changed: (projectId: string) => void;
  publish: (name: string, data: object) => void;
  /** `strictness.get` is refused. */
  failing: boolean;
  /** While set, the answers to `strictness.get` wait here. */
  held?: (() => void)[];
  /** Ends the connection, and the core stays away. */
  cut: () => void;
};
type StepsWindow = { ADE_STEPS: Steps };

/** Call it before the bridge is added: it takes the bridge as the page gets it. */
export const addSteps = (
  page: Page,
  read: Common_strictness_get_result,
  known: string[],
  others: Record<string, Common_strictness_get_result> = {},
  reviewTask?: Common_TaskDetail,
) =>
  page.addInitScript(
    (given) => {
      type Internals = {
        invoke: (command: string, args: unknown) => Promise<unknown>;
        transformCallback: (
          callback: (message: unknown) => void,
          once?: boolean,
        ) => number;
      };
      const encoder = new TextEncoder();
      const decoder = new TextDecoder();
      let write: ((frame: object) => void) | undefined;
      let end: (() => void) | undefined;
      let away = false;
      let event = 1_000;
      const publish = (name: string, data: object) =>
        write?.({ t: "evt", sub: 1, ev: ++event, name, data });
      const steps: Steps = {
        ...given,
        asked: [],
        set: [],
        taskSet: [],
        grants: [],
        changed: (project_id) => publish("strictness.updated", { project_id }),
        publish,
        failing: false,
        cut: () => {
          away = true;
          end?.();
        },
      };
      Object.assign(window, { ADE_STEPS: steps });

      // The page counts the core's messages, so one more takes its place in line.
      const relay = (callback: (message: unknown) => void) => {
        let index = 0;
        const send = (frame: object) => {
          const body = encoder.encode(JSON.stringify(frame));
          const message = new Uint8Array(body.length + 1);
          message.set(body, 1);
          callback({ index: index++, message });
        };
        const close = () => {
          const said = encoder.encode(JSON.stringify({ reason: "closed" }));
          const message = new Uint8Array([0xff, ...said]);
          callback({ index: index++, message });
        };
        return (raw: unknown) => {
          const message = (raw as { message?: unknown } | null)?.message;
          if (!(message instanceof Uint8Array)) return callback(raw);
          write = send;
          end = close;
          const frame =
            message[0] === 0
              ? (JSON.parse(decoder.decode(message.subarray(1))) as {
                  t: string;
                  features?: string[];
                })
              : undefined;
          if (frame?.t === "welcome")
            send({
              ...frame,
              features: [...(frame.features ?? []), "strictness"],
            });
          // One count for both cores: the page drops an event with a lower one.
          else if (frame?.t === "evt" && "sub" in frame)
            send({ ...frame, ev: ++event });
          else callback({ index: index++, message });
        };
      };

      const answer = (id: number, op: string, args: unknown) => {
        const reply = (result: object) =>
          write?.({ t: "res", id, ev: 0, ok: true, result });
        const refuse = (code: string, details: object) =>
          write?.({
            t: "res",
            id,
            ev: 0,
            ok: false,
            error: {
              code,
              message: `fixture: ${code}`,
              retryable: false,
              admitted: false,
              details,
            },
          });
        const { project_id } = args as { project_id: string };
        const read = steps.others[project_id] ?? steps.read;
        if (op === "task.list")
          return reply({
            tasks: steps.tasks?.filter(
              (task) => task.project_id === project_id && task.state === "open",
            ),
            next: null,
          });
        if (op === "task.get") return reply({ task: steps.reviewTask });
        if (op === "task.update") {
          const task = steps.reviewTask;
          const grant = (args as Common_task_update_args).allow_review_round;
          const review = task?.review;
          if (
            !task ||
            !grant ||
            !review ||
            grant.opening !== review.opening ||
            grant.rounds_used !== review.rounds_used ||
            grant.max_rounds !== review.max_rounds
          ) {
            return refuse("conflict", { reason: "review_round_changed" });
          }
          steps.grants.push(grant);
          review.round_granted = true;
          return reply({ task });
        }
        if (op === "strictness.get") {
          steps.asked.push(project_id);
          const tell = () =>
            steps.failing
              ? refuse("unavailable", { dependency: "git" })
              : reply(structuredClone(read));
          return steps.held ? steps.held.push(tell) : tell();
        }
        const asked = args as {
          project_id: string;
          branch?: string;
          step: Common_StrictnessStep | null;
        };
        const { branch, step } = asked;
        // A step for one task (strictness.md 4): the task takes what its
        // picker says the choice gives, and the page hears of the task.
        const ofTask = (args as { task_id?: string }).task_id;
        if (ofTask !== undefined) {
          steps.taskSet.push({ task_id: ofTask, step });
          const task = steps.reviewTask;
          const choice = task?.strictness_picker?.choices.find(
            (choice) => choice.step === step,
          );
          if (!task || task.id !== ofTask || !choice)
            return refuse("not_found", { kind: "task", id: ofTask });
          if (choice.unavailable)
            return refuse("conflict", {
              reason: choice.unavailable,
              makers: read.makers,
            });
          const by = { kind: "owner" as const };
          const at = new Date().toISOString();
          delete task.strictness;
          delete task.destination_checks;
          if (choice.counts && choice.source && choice.values)
            task.strictness = {
              step: choice.counts,
              source: choice.source,
              values: choice.values,
              by,
              at,
            };
          if (choice.destination_checks)
            task.destination_checks = choice.destination_checks;
          steps.tasks = steps.tasks?.map((held) =>
            held.id === ofTask ? task : held,
          );
          steps.publish("task.updated", { task, event: null });
          return reply({ strictness: step && { step, by, at } });
        }
        steps.set.push({ ...(branch === undefined ? {} : { branch }), step });
        const place = branch ?? null;
        const strictness = step && {
          step,
          by: { kind: "owner" as const },
          at: new Date().toISOString(),
        };
        // A branch that Git does not find has no step at the next reading.
        read.places = read.places.filter((held) => held.branch !== place);
        if (branch !== undefined && step && !steps.known.includes(branch))
          return refuse("not_found", { kind: "branch", id: branch });
        if (strictness)
          read.places.push({
            branch: place,
            strictness,
            one_maker: false,
          });
        reply({ strictness });
      };

      let internals: Internals | undefined;
      Object.defineProperty(window, "__TAURI_INTERNALS__", {
        configurable: true,
        enumerable: true,
        get: () => internals,
        set: (bridge: Internals) => {
          const invoke = bridge.invoke.bind(bridge);
          internals = {
            ...bridge,
            transformCallback: (callback, once) =>
              bridge.transformCallback(relay(callback), once),
            invoke(command, args) {
              if (command === "core_open" && away)
                return Promise.reject(new Error("the core is not reachable"));
              if (command !== "core_send") return invoke(command, args);
              const {
                op,
                id,
                args: given,
              } = JSON.parse(
                decoder.decode((args as Uint8Array).subarray(1)),
              ) as { op?: string; id: number; args: unknown };
              if (
                op !== "strictness.get" &&
                op !== "strictness.set" &&
                !(op === "task.list" && steps.tasks) &&
                !(
                  steps.reviewTask &&
                  ((op === "task.get" &&
                    (given as { task?: { task_id?: string } }).task?.task_id ===
                      steps.reviewTask.id) ||
                    (op === "task.update" &&
                      (given as Common_task_update_args).task_id ===
                        steps.reviewTask.id))
                )
              )
                return invoke(command, args);
              setTimeout(() => answer(id, op, given));
              return Promise.resolve(null);
            },
          };
        },
      });
    },
    { read, known, others, reviewTask },
  );

/** The core returns a fresh review record on the next detail read. */
export const putReviewTask = (page: Page, task: Common_TaskDetail) =>
  page.evaluate((task) => {
    const steps = (window as unknown as StepsWindow).ADE_STEPS;
    steps.reviewTask = task;
    steps.publish("task.updated", { task, event: null });
  }, task);

export const roundGrants = (page: Page) =>
  page.evaluate(() => (window as unknown as StepsWindow).ADE_STEPS.grants);

/** What the page asked the core to set so far. */
export const stepsSet = (page: Page) =>
  page.evaluate(() => (window as unknown as StepsWindow).ADE_STEPS.set);

/** What the page asked the core to set for a task so far. */
export const taskStepsSet = (page: Page) =>
  page.evaluate(() => (window as unknown as StepsWindow).ADE_STEPS.taskSet);

/** Another window or the core changed the steps, and the page hears of it. */
export const changeSteps = (
  page: Page,
  projectId: string,
  read: Common_strictness_get_result,
) =>
  page.evaluate(
    ({ projectId, read }) => {
      const steps = (window as unknown as StepsWindow).ADE_STEPS;
      steps.read = read;
      steps.changed(projectId);
    },
    { projectId, read },
  );

/** The projects whose steps the page read so far. */
export const stepsAsked = (page: Page) =>
  page.evaluate(() => (window as unknown as StepsWindow).ADE_STEPS.asked);

/**
 * An account goes or comes. The core says only that, and never which project
 * has models of other makers now.
 */
export const changeAccounts = (
  page: Page,
  event:
    | { name: "account.removed"; data: { account_id: string } }
    | { name: "account.added"; data: { account: Common_Account } },
  reads: Record<string, Common_strictness_get_result>,
) =>
  page.evaluate(
    ({ event, reads }) => {
      const steps = (window as unknown as StepsWindow).ADE_STEPS;
      Object.assign(steps.others, reads);
      steps.publish(event.name, event.data);
    },
    { event, reads },
  );

/** From now on these are the open tasks; the core publishes the first. */
export const putTasks = (page: Page, tasks: Common_TaskSummary[]) =>
  page.evaluate((tasks) => {
    const steps = (window as unknown as StepsWindow).ADE_STEPS;
    steps.tasks = tasks;
    steps.publish("task.updated", { task: tasks[0], event: null });
  }, tasks);

/** From now on `strictness.get` has no answer, until this is called with false. */
export const holdReads = (page: Page, hold: boolean) =>
  page.evaluate((hold) => {
    const steps = (window as unknown as StepsWindow).ADE_STEPS;
    const held = steps.held ?? [];
    steps.held = hold ? held : undefined;
    if (!hold) for (const tell of held) tell();
  }, hold);

/** Tells whether the text has stood on the page since, even for a moment. */
export async function everShown(page: Page, text: string) {
  const seen = await page.evaluateHandle((text) => {
    const seen = { ever: false };
    const look = () => {
      seen.ever ||= document.body.textContent.includes(text);
    };
    look();
    new MutationObserver(look).observe(document.body, {
      childList: true,
      characterData: true,
      subtree: true,
    });
    return seen;
  }, text);
  return () => seen.evaluate(({ ever }) => ever);
}

/** From now on the core refuses to read the steps, or reads them again. */
export const failReads = (page: Page, failing: boolean) =>
  page.evaluate((failing) => {
    (window as unknown as StepsWindow).ADE_STEPS.failing = failing;
  }, failing);

/** Ends the page's connection, and the core stays away. */
export const cutCore = (page: Page) =>
  page.evaluate(() => (window as unknown as StepsWindow).ADE_STEPS.cut());
