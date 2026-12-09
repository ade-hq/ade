// The frame of a project tab other than the overview: its title and body.
import type { JSX } from "@solidjs/web";
import { createUniqueId } from "solid-js";
import "./overview.css";

export function TabPanel(props: { title: string; children: JSX.Element }) {
  const titleId = createUniqueId();
  return (
    <section class="tab-panel" aria-labelledby={titleId}>
      <h3 id={titleId}>{props.title}</h3>
      {props.children}
    </section>
  );
}
