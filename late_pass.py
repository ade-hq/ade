# A pass of the recovery opens its episodes 0.7 s after it has begun, later than two looks at the limits.
p = "crates/ade-core/src/supervisor/duty.rs"
s = open(p, encoding="utf-8", newline="").read()
a = "    if service.recovery.scan.swap(false, Ordering::AcqRel) {\n"
assert s.count(a) == 1
open(p, "w", encoding="utf-8", newline="").write(s.replace(a, "    std::thread::sleep(std::time::Duration::from_millis(700));\n" + a))
