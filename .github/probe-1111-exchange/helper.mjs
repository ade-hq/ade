import { connect } from "node:net";

const socket = connect(process.argv[2]);
socket.on("data", (bytes) => process.stdout.write(bytes));
socket.on("error", () => { process.exitCode = 1; });
