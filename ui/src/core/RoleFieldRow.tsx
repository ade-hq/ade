import type { JSX } from "@solidjs/web";
import "./role-fields.css";

export function RoleFieldRow(props: { children: JSX.Element; class?: string }) {
  return <div class={["role-field-row", props.class]}>{props.children}</div>;
}
