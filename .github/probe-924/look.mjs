// The command that the agent runs: which of its variables hold the key. Names only.
import { KEY } from "./shared.mjs";
const names = Object.keys(process.env).filter((name) => process.env[name]?.includes(KEY));
console.log(`LOOK ran, variables with the key: [${names.join(",")}]`);
