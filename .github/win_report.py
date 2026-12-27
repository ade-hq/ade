# One round: its result, the slow writes and stalls, and which of them lie in the 30 s before a red.
import re, sys
slow, reds, result, sofar = [], [], "NO RESULT", ""
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    at, _, rest = line.rstrip().partition(" ")
    if not at.isdigit():
        continue
    if found := re.search(r"probe: (DISK took|STALL of) (\d+) ms from (\d+)", rest):
        slow.append((int(found[3]), int(found[2]), found[1].split()[0]))
    elif "probe: DISK so far" in rest:
        sofar = rest[rest.index("probe:"):]
    elif "panicked at" in rest:
        reds.append((int(at), rest[:300]))
    elif "test result:" in rest:
        result = rest
print(result)
print(sofar)
for kind in ("DISK", "STALL"):
    of = [took for _, took, what in slow if what == kind]
    print(f"{kind}: {len(of)} slow, {sum(of)} ms together, longest {sorted(of)[-6:]}")
for at, took, what in slow:
    print(f"   {what} {took} ms, {at} to {at + took}")
for at, text in reds:
    near = [f"{what} {took} ms, {at - start} ms before" for start, took, what in slow if at - 30_000 <= start + took and start <= at]
    print(f"RED at {at}: {text}\n   in the 30 s before it: {near or 'nothing slow'}")
