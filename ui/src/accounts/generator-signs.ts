// The signs that another program writes a folder (accounts.md 2.5), in the
// person's words. The core sends each as an English line and as a kind.
import type { Common_account_generator_get_result } from "../ipc/wire.generated";
import { strings } from "../strings";

type Found = Pick<Common_account_generator_get_result, "evidence" | "signs">;
type Sign = NonNullable<Found["signs"]>[number];

const words = strings.accounts.generator.signs;

/** Nothing for a kind this page does not know, or one without its name. */
function said(sign: Sign, program?: string): string | undefined {
  const { kind, file, folder } = sign;
  switch (kind) {
    case "source":
      return folder && words.source(folder, program);
    case "fence":
      return file && words.fence(file);
    case "hooks_lock":
      return file && words.hooksLock(file);
    case "home_link":
      return folder && words.homeLink(folder);
    case "outside_link":
      return words.outsideLink;
    default:
      return undefined;
  }
}

/** The core's own line stands where there are no words; no line stands twice. */
export function signLines(
  { evidence, signs }: Found,
  program?: string,
): string[] {
  const lines = evidence.map((line, index) => {
    const sign = signs?.[index];
    return (sign && said(sign, program)) || line;
  });
  return [...new Set(lines)];
}
