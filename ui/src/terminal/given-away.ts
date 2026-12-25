// The terminal of a window whose connection another window took (ADE-748). Its
// view stands still, and the next connection brings a new view in its place.

/** What the person was doing in the view that stood still. */
export interface LeftTerminal {
  terminalId: string;
  /** The keys went into this terminal, so they do again in the next view. */
  focused: boolean;
  /** A key was pressed that no program got. */
  refusedKeys: boolean;
}

let left: LeftTerminal | undefined;

export function leaveTerminal(terminal: LeftTerminal): void {
  left = terminal;
}

/** Once, for the next view of the same terminal. */
export function takeLeft(terminalId: string): LeftTerminal | undefined {
  const own = left?.terminalId === terminalId ? left : undefined;
  left = undefined;
  return own;
}
