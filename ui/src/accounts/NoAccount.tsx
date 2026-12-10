// ADE-73: where a start finds no account of a client, one line with a link to
// «Настройки» › «Аккаунты»; the found folders and sign-in live there only
// (accounts.md 2.2).
import { ClientName } from "../clients/ClientMark";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import "./accounts.css";

const text = strings.accounts;

export function NoAccount(props: {
  client: Common_AccountClient;
  id?: string;
}) {
  const href = settingsHref("accounts");
  const name = () => text.clients[props.client];
  return (
    <p class="no-account" id={props.id}>
      <ClientName client={props.client}>
        {text.start.missing(name())}
      </ClientName>
      <span aria-hidden="true">·</span>
      <a
        href={href}
        aria-label={text.addMenu(name())}
        onClick={(event) => followInApp(event, href)}
      >
        {text.start.add}
      </a>
    </p>
  );
}
