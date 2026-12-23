// The words on the row a pressed notification opened; its edge is in
// waiting.css.
import { strings } from "../strings";
import "./waiting.css";

export function NoticeMark() {
  return <span class="waiting-mark">{strings.waiting.fromNotice}</span>;
}
