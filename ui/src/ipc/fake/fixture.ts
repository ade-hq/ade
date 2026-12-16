/** VT transcript for the demo session. The fake never launches a shell. */
export const startup = [
  "\x1b[1;38;5;141mADE\x1b[0m  \x1b[38;5;250m/demo\x1b[0m\r\n",
  "\x1b[2mДемонстрационная сессия\x1b[0m\r\n\r\n",
  "\x1b[38;5;114m✓\x1b[0m Проект открыт\r\n",
  "\x1b[38;5;114m✓\x1b[0m Терминал готов\r\n\r\n",
].join("");

export const prompt = "\x1b[38;5;141made\x1b[0m \x1b[38;5;114m❯\x1b[0m ";

export const live = [
  "\x1b[5n\x1b[6n\x1b[?6n\x1b[c\x1b[>c\x1b[>q\x1b[4$p\x1b[?7$p",
  "\x1bP$qm\x1b\\",
  "\x1b]4;0;?\x07\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]52;c;?\x07",
  prompt,
].join("");
