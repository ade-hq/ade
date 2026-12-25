// ADE-694: a core that knows how strictly agents work (strictness.md 4 and 8),
// for the fake core of control-core.ts. It adds the feature to the welcome,
// answers `strictness.get` and `strictness.set` itself and passes the rest on.
import type { Page } from "@playwright/test";
import type {
  Common_StrictnessStep,
  Common_strictness_get_result,
} from "../../src/ipc/wire.generated";

type Steps = {
  read: Common_strictness_get_result;
  /** The branches that Git finds. */
  known: string[];
  /** What the page asked to set, in order. */
  set: { branch?: string; step: Common_StrictnessStep | null }[];
  changed: (projectId: string) => void;
};
type StepsWindow = { ADE_STEPS: Steps };

/** Call it before the bridge is added: it takes the bridge as the page gets it. */
export const addSteps = (
  page: Page,
  read: Common_strictness_get_result,
  known: string[],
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
      let event = 1_000;
      const steps: Steps = {
        ...given,
        set: [],
        changed: (project_id) =>
          write?.({
            t: "evt",
            sub: 1,
            ev: ++event,
            name: "strictness.updated",
            data: { project_id },
          }),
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
        return (raw: unknown) => {
          const message = (raw as { message?: unknown } | null)?.message;
          if (!(message instanceof Uint8Array)) return callback(raw);
          write = send;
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
          else callback({ index: index++, message });
        };
      };

      const answer = (id: number, op: string, args: unknown) => {
        const reply = (result: object) =>
          write?.({ t: "res", id, ev: 0, ok: true, result });
        if (op === "strictness.get") return reply(structuredClone(steps.read));
        const asked = args as {
          project_id: string;
          branch?: string;
          step: Common_StrictnessStep | null;
        };
        const { branch, step } = asked;
        steps.set.push({ ...(branch === undefined ? {} : { branch }), step });
        if (branch !== undefined && step && !steps.known.includes(branch))
          return write?.({
            t: "res",
            id,
            ev: 0,
            ok: false,
            error: {
              code: "not_found",
              message: "No such branch",
              retryable: false,
              admitted: false,
              details: { kind: "branch", id: branch },
            },
          });
        const place = branch ?? null;
        const strictness = step && {
          step,
          by: { kind: "owner" as const },
          at: new Date().toISOString(),
        };
        steps.read.places = steps.read.places.filter(
          (held) => held.branch !== place,
        );
        if (strictness)
          steps.read.places.push({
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
              if (command !== "core_send") return invoke(command, args);
              const {
                op,
                id,
                args: given,
              } = JSON.parse(
                decoder.decode((args as Uint8Array).subarray(1)),
              ) as { op?: string; id: number; args: unknown };
              if (op !== "strictness.get" && op !== "strictness.set")
                return invoke(command, args);
              setTimeout(() => answer(id, op, given));
              return Promise.resolve(null);
            },
          };
        },
      });
    },
    { read, known },
  );

/** What the page asked the core to set so far. */
export const stepsSet = (page: Page) =>
  page.evaluate(() => (window as unknown as StepsWindow).ADE_STEPS.set);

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
