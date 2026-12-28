import type { JSX } from "@solidjs/web";
import {
  createContext,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  useContext,
} from "solid-js";
import type { Common_Account } from "../ipc/wire.generated";
import { paidBilling } from "./paid-billing";

type Notices = Map<string, string>;
type NoticeContext = {
  notices: () => Notices;
  update: (row: string, account?: string) => void;
};
type LinkedChargeNotice = {
  line: string | undefined;
  sharedId?: string;
  differentAccounts?: boolean;
};
type ChargeNoticeLink = {
  link: (
    account: Common_Account | undefined,
    line: string | undefined,
  ) => LinkedChargeNotice;
  onLink: (notice: LinkedChargeNotice | undefined) => void;
};
const NoticeScope = createContext<NoticeContext | ChargeNoticeLink | null>(
  null,
);

/** Two actions may describe the same charges using one visible line. */
export function LinkedChargeNoticeScope(
  props: ChargeNoticeLink & { children: JSX.Element },
) {
  return <NoticeScope value={props}>{props.children}</NoticeScope>;
}

/** A roster can offer several starts on the same subscription. One row explains its charge. */
export function ChargeNoticeScope(props: { children: JSX.Element }) {
  const [notices, setNotices] = createSignal<Notices>(new Map());
  const update = (row: string, account?: string) =>
    setNotices((current) => {
      if (current.get(row) === account) return current;
      const next = new Map(current);
      if (account) next.set(row, account);
      else next.delete(row);
      return next;
    });
  return (
    <NoticeScope value={{ notices, update }}>{props.children}</NoticeScope>
  );
}

export function useChargeNotice(
  row: string,
  account: () => Common_Account | undefined,
  line: () => string | undefined,
) {
  const scope = useContext(NoticeScope);
  const own = () => (line() ? row : undefined);
  if (!scope) return { visible: line, descriptionId: own };
  if ("link" in scope) {
    const note = createMemo(() => scope.link(account(), line()));
    createEffect(note, scope.onLink);
    onCleanup(() => scope.onLink(undefined));
    return {
      visible: () => note().line,
      descriptionId: () => note().sharedId ?? own(),
    };
  }
  const subscription = () => {
    if (!line()) return undefined;
    const entry = account();
    return entry?.kind === "subscription" && !paidBilling(entry)
      ? entry.id
      : undefined;
  };
  createEffect(subscription, (id) => scope.update(row, id));
  onCleanup(() => scope.update(row));
  const descriptionId = () => {
    const id = subscription();
    if (!id) return own();
    for (const [entry, account] of scope.notices()) {
      if (account === id) return entry;
    }
  };
  return {
    visible: () => (descriptionId() === row ? line() : undefined),
    descriptionId,
  };
}
