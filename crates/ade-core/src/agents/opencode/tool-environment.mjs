const variables = [
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "XDG_CACHE_HOME",
  "XDG_STATE_HOME",
  "TMPDIR",
  "TMP",
  "TEMP",
];

export default {
  id: "ade-tool-environment",
  async setup(ctx) {
    await ctx.shell.hook("create.before", ({ env }) => {
      delete env.ADE_OPENCODE_LOCAL_KEY;
      delete env.OPENCODE_PASSWORD;
      delete env.OPENCODE_SERVER_PASSWORD;
      delete env.OPENCODE_SERVER_URL;
      for (const name of variables) {
        const saved = `ADE_OPENCODE_TOOL_${name}`;
        env[name] = process.env[saved] ?? "";
        delete env[saved];
      }
    });
  },
};
