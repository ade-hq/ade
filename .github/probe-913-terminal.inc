      case "terminal.attach": {
        const stream = index + 1;
        const terminal = setup.terminal;
        result({
          stream,
          mode: (args as Args<"terminal.attach">).mode ?? "control",
          mode_used: "snapshot",
          generation: terminal.generation,
          state: terminal.state,
          size: terminal.size,
          output_epoch: epoch,
          seq_head: 0,
        } satisfies Result<"terminal.attach">);
        send({
          t: "evt",
          stream,
          name: "stream.snapshot",
          data: {
            snap: 1,
            seq: 0,
            generation: terminal.generation,
            ...terminal.size,
            encoding: "vt-replay-1",
            bytes: 0,
          },
        });
        return;
      }
      case "terminal.resize": {
        const { cols, rows } = args as Args<"terminal.resize">;
        return result({ size: { cols, rows } } satisfies Result<"terminal.resize">);
      }
