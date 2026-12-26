# Sums up the proof: starts on a key, and how old the client's word was at each start.
import re, sys
text = open("cases.log", encoding="utf-8", errors="replace").read()
rounds = text.count("ROUND ")
key = re.findall(r"^ran: .*?(\d+) started.*$", text, re.M)
print(f"SUM rounds {rounds}, lines about starts {len(key)}, most starts in one line {max(map(int, key), default=0)}")
for name in sorted(set(re.findall(r"^test (\S+) \.\.\. ", text, re.M))):
    ok = len(re.findall(rf"^test {re.escape(name)} \.\.\. ok", text, re.M)); bad = len(re.findall(rf"^test {re.escape(name)} \.\.\. FAILED", text, re.M))
    print(f"SUM {name.split('::')[-1]}: {ok} ok, {bad} red")
ages = [tuple(map(int, one)) for one in re.findall(r"asked (-?\d+) ms before it and answered (-?\d+) ms before", text)]
if ages:
    for i, what in ((0, "asked"), (1, "answered")):
        all_ = sorted(one[i] for one in ages); print(f"SUM {what} before the start: {len(all_)} starts, median {all_[len(all_)//2]} ms, worst {all_[-1]} ms")
print("SUM starts nobody was asked for:", text.count("the client was never asked for it"))
