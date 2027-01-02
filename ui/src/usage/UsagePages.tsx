// The rail's «Лимиты» and «Ресурсы»: what the address asks for, and the name
// and mode of the project it narrows them to.
import { Match, Switch, createMemo, useContext } from "solid-js";
import {
  ProjectsSourceContext,
  singleAgentMode,
} from "../data/projects-source";
import { noValue } from "../overview/parts";
import { createUsagePlace } from "./address";
import { LimitsView } from "./LimitsView";
import { ResourcesView, UsageSpendDetails } from "./ResourcesView";

export function UsagePage(props: {
  section: "limits" | "resources";
  title: string;
}) {
  const { place, change } = createUsagePlace();
  const source = useContext(ProjectsSourceContext);
  const projects = createMemo(() => source.listProjects());
  // Read only within a scope: all projects need no name to wait for.
  const project = () => {
    const { scope } = place();
    return scope === null
      ? null
      : (projects().find((item) => item.id === scope) ?? null);
  };
  const name = () =>
    place().scope === null ? null : (project()?.name ?? noValue);
  const single = () => {
    const current = project();
    return current !== null && singleAgentMode(current, Boolean(source.core));
  };
  return (
    <Switch>
      <Match when={props.section === "resources"}>
        <ResourcesView
          title={props.title}
          place={place()}
          scopeName={name()}
          onChange={change}
        />
      </Match>
      <Match when={place().by !== null && place().by !== "matrix"}>
        <UsageSpendDetails
          place={place()}
          scopeName={name()}
          single={single()}
          onChange={change}
        />
      </Match>
      <Match when={true}>
        <LimitsView
          title={props.title}
          place={place()}
          scopeName={name()}
          onChange={change}
        />
      </Match>
    </Switch>
  );
}
