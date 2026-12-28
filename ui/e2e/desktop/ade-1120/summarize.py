import json
import sys
from pathlib import Path

from PIL import Image

out = Path(sys.argv[1])
records = []
for line in (out / "window.log").read_text().splitlines():
    if line.startswith("ADE_E2E ADE-1120 SAMPLE "):
        records.append(json.loads(line.removeprefix("ADE_E2E ADE-1120 SAMPLE ")))
    else:
        print(line)

frames = []
for line in (out / "core-counters.log").read_text().splitlines():
    if line.startswith("ADE-1120 SENT "):
        frames.append(tuple(map(int, line.removeprefix("ADE-1120 SENT ").split())))
    else:
        print(line)

failures = 0
for scene in ("wide-draft", "attach-locked", "resize-locked"):
    checkpoints = [rec for rec in records if rec["scene"] == scene]
    samples = [rec for rec in checkpoints if rec["label"].endswith("s")]
    stream = next((rec["ack"]["stream"] for rec in reversed(samples) if rec.get("ack")), None)
    first_seq = {}
    for sample in checkpoints:
        ack = sample.get("ack")
        observed_stream = ack["stream"] if ack else stream
        sent = [frame for frame in frames if frame[1] == observed_stream and frame[0] <= sample["at"]]
        if ack:
            first_seq.setdefault(observed_stream, ack["seq"])
        sample["acknowledgedOutputSinceFirstSample"] = (
            ack["seq"] - first_seq[observed_stream] if ack else None
        )
        sample["sentBytes"] = sum(frame[3] for frame in sent)
        sample["sentSeq"] = max((seq + length for _, _, seq, length, kind in sent if kind == 1), default=None)
        sample["sentSnapshotBytes"] = sum(frame[3] for frame in sent if frame[4] == 2)
        path = out / f'{scene}-{sample["label"]}.png'
        ink = None
        if path.exists() and sample.get("rect"):
            x, y, scale = sample["rect"]
            with Image.open(path) as image:
                region = tuple(round(value * scale) for value in (x, y, x + 200, y + 26))
                ink = sum(
                    g > 150 and g - max(r, b) > 55
                    for r, g, b in image.crop(region).convert("RGB").getdata()
                )
        sample["greenPixels"] = ink
        print("ADE-1120 SAMPLE", json.dumps(sample, separators=(",", ":")))

    later = [sample for sample in samples if sample["label"] in ("30s", "60s")]
    ready = [sample for sample in later if sample.get("status") == "attached"
             and sample.get("buffer", {}).get("tick") is not None and sample.get("greenPixels", 0)]
    expected_cols = 290 if scene == "attach-locked" else 64
    full = (
        len(samples) == 4 and len(ready) == 2
        and all(sample["buffer"]["cols"] == expected_cols for sample in ready)
        and ready[1]["buffer"]["tick"] > ready[0]["buffer"]["tick"]
        and ready[1]["sentBytes"] > ready[0]["sentBytes"]
        and ready[1]["ack"]["seq"] > ready[0]["ack"]["seq"]
        and all(sample.get("greenPixels") is not None for sample in samples if sample["status"] == "attached")
    )
    if scene == "wide-draft":
        wide = next((sample for sample in checkpoints if sample["label"] == "wide"), {})
        full = full and bool(wide.get("greenPixels")) and bool(samples[0].get("greenPixels"))
    failures += not full
    print(f"ADE-1120 RESULT {scene} samples={len(samples)} recovered_and_painting={bool(full)}")

sys.exit(bool(failures))
