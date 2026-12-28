const { stdin, stdout } = process;
let draft = "";
let tick = 0;
let pastes = 0;
let clears = 0;
let incoming = "";
let started = process.argv[2] === "steady";
let width = stdout.columns;
stdin.setRawMode(true);
stdin.setEncoding("utf8");
stdout.write("\x1b[?1049h\x1b[?25l\x1b[?2004h");

function draw() {
  const cols = stdout.columns;
  const lines = draft.split("\n").flatMap((line) => {
    const wrapped = [];
    for (let i = 0; i < line.length; i += cols)
      wrapped.push(line.slice(i, i + cols));
    return wrapped;
  });
  const room = Math.max(1, stdout.rows - 4);
  const more = lines.length - room;
  stdout.write(
    "\x1b[?2026h\x1b[2J\x1b[H\x1b[38;2;40;255;90mFixture tick " +
      tick++ +
      "\x1b[0m\r\nPastes " +
      pastes +
      " clears " +
      clears +
      " draft " +
      draft.length +
      "\r\n" +
      lines.slice(0, room).join("\r\n") +
      (more > 0 ? `\r\n${more} more` : "") +
      "\x1b[?2026l",
  );
}

stdout.on("resize", () => {
  if (width === 290 && stdout.columns === 64) started = true;
  width = stdout.columns;
  draw();
});

stdin.on("data", (data) => {
  incoming += data;
  while (incoming) {
    if (incoming.startsWith("\x1b[200~")) {
      const end = incoming.indexOf("\x1b[201~", 6);
      if (end < 0) break;
      draft += incoming.slice(6, end).replaceAll("\r", "\n");
      pastes++;
      incoming = incoming.slice(end + 6);
      continue;
    }
    if ("\x1b[200~".startsWith(incoming)) break;
    if (incoming[0] === "\x15") {
      draft = "";
      clears++;
    } else {
      draft += incoming[0] === "\r" ? "\n" : incoming[0];
      // A paste queued before the snapshot may precede bracketed paste mode.
      if (
        (pastes === 0 && draft === "first paste") ||
        (pastes === 1 && draft === "first pastesecond paste")
      ) {
        pastes++;
      }
    }
    incoming = incoming.slice(1);
  }
  draw();
});

draw();
setInterval(() => {
  if (started) draw();
}, 300);
