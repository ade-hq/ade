import { readFileSync, writeFileSync } from "node:fs";

function patch(path, marker, replacement) {
  const source = readFileSync(path, "utf8");
  if (source.split(marker).length !== 2)
    throw Error(`Missing or ambiguous probe site in ${path}: ${marker}`);
  writeFileSync(
    path,
    source.replace(marker, () => replacement),
  );
}

const view = "ui/src/terminal/view.tsx";
patch(
  view,
  "    terminal.open(host);",
  String.raw`    terminal.open(host);
    const probe = {
      parsed: 0, rendered: 0, renders: 0, parsedBytes: 0,
      fitColumns(cols: number) {
        let low = 100;
        let high = 3500;
        while (low <= high) {
          const middle = Math.floor((low + high) / 2);
          host.style.inlineSize = middle + "px";
          const measured = fit.proposeDimensions()?.cols;
          if (measured === cols) return true;
          if (!measured || measured < cols) low = middle + 1;
          else high = middle - 1;
        }
        return false;
      },
      read() {
        const buffer = terminal.buffer.active;
        let nonemptyRows = 0;
        let tick = null;
        let draftRows = 0;
        let more = null;
        let input = null;
        for (let row = buffer.viewportY; row < buffer.viewportY + terminal.rows; row++) {
          const line = buffer.getLine(row)?.translateToString(true) ?? "";
          if (line.trim()) nonemptyRows++;
          if (line.includes("Draft")) draftRows++;
          const marker = /Fixture tick (\d+)/.exec(line);
          const overflow = /([0-9]+) more/.exec(line);
          const counts = /Pastes (\d+) clears (\d+) draft (\d+)/.exec(line);
          if (counts) input = { pastes: Number(counts[1]), clears: Number(counts[2]), draft: Number(counts[3]) };
          if (marker) tick = Number(marker[1]);
          if (overflow) more = Number(overflow[1]);
        }
        return { nonemptyRows, tick, draftRows, more, input, cols: terminal.cols, rows: terminal.rows };
      },
    };
    Object.assign(host, { ade1120: probe });
    terminal.onRender(() => {
      probe.renders++;
      probe.rendered = probe.parsed;
    });
    Object.assign(terminal, { ade1120Paint: probe });`,
);

patch(
  view,
  "          terminal.write(bytes, () => {",
  `          terminal.write(bytes, () => {
            const probe = (terminal as typeof terminal & {
              ade1120Paint?: { parsed: number; parsedBytes: number }
            }).ade1120Paint;
            if (probe) {
              probe.parsed++;
              probe.parsedBytes += bytes.length;
            }`,
);

patch(
  "ui/src/terminal/attachment.ts",
  "    if (this.isCurrent(active, segment) && seq >= active.server.seq_head) {",
  `    window.dispatchEvent(new CustomEvent("ade-1120-ack", {
      detail: { stream: active.server.stream, seq, snap: segment.snap },
    }));
    if (this.isCurrent(active, segment) && seq >= active.server.seq_head) {`,
);

patch(
  "crates/ade-core/src/ipc/local.rs",
  "        self.write_frame(1, data).await",
  `        self.write_frame(1, data).await?;
        #[cfg(feature = "test-loopback")]
        if data.len() > 16 && std::env::var_os("ADE_1120_CONTROL").is_some() {
            let wall_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
            let stream = u32::from_be_bytes(data[4..8].try_into().expect("stream"));
            let seq = u64::from_be_bytes(data[8..16].try_into().expect("sequence"));
            eprintln!("ADE-1120 SENT {wall_ms} {stream} {seq} {} {}", data.len() - 16, data[0]);
        }
        Ok(())`,
);

const cleanup =
  "pub(super) async fn run(service: Weak<Service>, cleanup: Arc<Cleanup>) {";
patch(
  "crates/ade-core/src/supervisor/cleanup.rs",
  cleanup,
  cleanup +
    `
    #[cfg(feature = "test-loopback")]
    if let Some(directory) = std::env::var_os("ADE_1120_CONTROL") {
        let service = service.clone();
        std::thread::spawn(move || {
            use std::{fs, path::PathBuf, thread, time::{Duration, Instant}};
            let directory = PathBuf::from(directory);
            let deadline = Instant::now() + Duration::from_secs(350);
            for scene in ["attach-locked", "resize-locked"] {
                while !directory.join(format!("{scene}-hold")).exists() {
                    if Instant::now() >= deadline { return; }
                    thread::sleep(Duration::from_millis(25));
                }
                let Some(store) = service.upgrade().and_then(|service| service.store_handle()) else { return; };
                let guard = store.lock().expect("probe store lock");
                let start = Instant::now();
                fs::write(directory.join(format!("{scene}-held")), "").expect("probe held");
                thread::sleep(Duration::from_secs(14));
                drop(guard);
                let elapsed = start.elapsed().as_millis();
                fs::write(directory.join(format!("{scene}-released")), elapsed.to_string()).expect("probe released");
                eprintln!("ADE-1120 LOCK {scene} {elapsed}");
            }
        });
    }`,
);

const resize =
  "    fn resize(&self, size: PtySize) -> Result<(), PlatformError> {";
patch(
  "crates/ade-platform/src/linux/pty.rs",
  resize,
  resize +
    `
        if size.cols() == 64
            && let Some(directory) = std::env::var_os("ADE_1120_CONTROL")
        {
            let directory = std::path::PathBuf::from(directory);
            if self.size().cols() == 290 && std::fs::remove_file(directory.join("delay-resize")).is_ok() {
                let start = std::time::Instant::now();
                eprintln!("ADE-1120 RESIZE HOLD");
                std::thread::sleep(std::time::Duration::from_secs(15));
                eprintln!("ADE-1120 RESIZE RELEASE {}", start.elapsed().as_millis());
            }
        }`,
);
