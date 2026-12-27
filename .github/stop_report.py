# Every stop of a core: how long it took, and each step of the long and the forced ones.
import re, sys
stops, open_, stalls = [], {}, []
line_of = re.compile(r"stop: (0x[0-9a-f]+) (.*)")
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    if "stop: STALL" in line:
        stalls.append(line.strip()[-120:])
        continue
    found = line_of.search(line)
    if not found:
        continue
    core, rest = found.groups()
    asked = re.match(r"ASKED at (\d+) by (.*)", rest)
    if asked:
        stop = {"core": core, "at": int(asked[1]), "by": asked[2], "last": int(asked[1]), "forced": False, "steps": []}
        stops.append(stop)
        open_[core] = stop
        continue
    stop = open_.get(core)
    if stop is None:
        continue
    at = re.search(r" at (\d+)", rest)
    if rest.startswith("FORCED"):
        stop["forced"] = True
    elif at:
        stop["last"] = max(stop["last"], int(at[1]))
    stop["steps"].append((int(at[1]) - stop["at"] if at else -1, rest))
took = sorted(stop["last"] - stop["at"] for stop in stops)
if not took:
    sys.exit("NO STOPS READ")
print(f"stops {len(took)}, median {took[len(took) // 2]} ms, 95 of 100 within {took[len(took) * 95 // 100]} ms, longest {took[-8:]}")
print(f"forced {sum(stop['forced'] for stop in stops)}, stalls of the process over 1 s {len(stalls)}")
for one in stalls[:20]:
    print(one)
long = [stop for stop in stops if stop["forced"] or stop["last"] - stop["at"] > 5000]
for stop in sorted(long, key=lambda stop: (not stop["forced"], stop["at"] - stop["last"]))[:6]:
    print(f"== {stop['core']} asked at {stop['at']} by {stop['by']}, {stop['last'] - stop['at']} ms, forced {stop['forced']}")
    for after, rest in stop["steps"][:140]:
        print(f"   +{after} {rest[:260]}")
