# ADE-967: two clocks beside the tests, each in a thread of its own. Test file only.
import sys
T = sys.argv[1]
text = open(T, encoding="utf-8", newline="").read()
def once(old, new):
    global text
    assert text.count(old) == 1, (text.count(old), old)
    text = text.replace(old, new)
once("        let trace = Arc::new(Trace::default());\n", "        probe_clocks();\n        let trace = Arc::new(Trace::default());\n")
once("impl Drop for Core {\n", '''/// Says when this process stood still for more than a second, and when the disk of the tests took more
/// than 300 ms for a file of 4 KiB written and synced.
fn probe_clocks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        thread::spawn(|| {
            let path = std::env::temp_dir().join(format!("probe-disk-{}", std::process::id()));
            let (mut writes, mut longest, mut said) = (0, 0, now());
            loop {
                let (at, from) = (now(), std::time::Instant::now());
                let mut file = std::fs::File::create(&path).unwrap();
                std::io::Write::write_all(&mut file, &[7; 4096]).unwrap();
                file.sync_all().unwrap();
                drop(file);
                let took = from.elapsed().as_millis();
                writes += 1;
                longest = longest.max(took);
                if took > 300 {
                    println!("\\nprobe: DISK took {took} ms from {at}");
                }
                if now() - said > 10_000 {
                    println!("\\nprobe: DISK so far {writes} writes, longest {longest} ms");
                    said = now();
                }
                thread::sleep(Duration::from_millis(250));
            }
        });
        thread::spawn(|| {
            loop {
                let (at, from) = (now(), std::time::Instant::now());
                thread::sleep(Duration::from_millis(100));
                let took = from.elapsed().as_millis();
                if took > 1_000 {
                    println!("\\nprobe: STALL of {took} ms from {at}");
                }
            }
        });
    });
}

impl Drop for Core {
''')
open(T, "w", encoding="utf-8", newline="").write(text)
