import aliases from "./role-titles.json" with { type: "json" };

const titles = new Map(Object.entries(aliases));

/** An exact old default has one displayed title, regardless of interface language. */
export function shownRoleTitle(title: string): string {
  return titles.get(title) ?? title;
}

export function withShownRoleTitle<T extends { title: string }>(role: T): T {
  const title = shownRoleTitle(role.title);
  return title === role.title ? role : { ...role, title };
}
