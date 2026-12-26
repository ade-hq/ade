// The command that the agent runs: which of its variables hold the key. Names only.
import { KEY, OTHER } from "./shared.mjs";
const holding = (key) => Object.keys(process.env).filter((name) => process.env[name]?.includes(key)).join(",");
console.log(`LOOK ran, variables with the key: [${holding(KEY)}], with another key: [${holding(OTHER)}]`);
