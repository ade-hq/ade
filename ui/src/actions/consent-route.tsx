import {
  createContext,
  createEffect,
  createSignal,
  onCleanup,
  useContext,
  type Accessor,
  type ParentProps,
} from "solid-js";

const ConsentRoute = createContext<Accessor<number>>();

export function ConsentRouteProvider(props: ParentProps<{ route: string }>) {
  const [version, setVersion] = createSignal(0);
  const leave = () => {
    setVersion((previous) => previous + 1);
  };
  createEffect(() => props.route, leave);
  window.addEventListener("popstate", leave);
  onCleanup(() => window.removeEventListener("popstate", leave));
  return <ConsentRoute value={version}>{props.children}</ConsentRoute>;
}

/** A pending consent can belong to one visit only, even after Back and Forward. */
export function useConsentRoute(selection?: Accessor<string | undefined>) {
  const version = useContext(ConsentRoute);
  return () => {
    const began = version?.();
    const address = location.href;
    const selected = selection?.();
    return () =>
      began === version?.() &&
      address === location.href &&
      selected === selection?.();
  };
}
