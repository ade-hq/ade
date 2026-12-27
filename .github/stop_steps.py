# ADE-967: the steps without the disk clock, and the parts of one terminal's end.
import re, sys
src = open(sys.argv[1], encoding="utf-8").read()
# The clock on the disk synced ten times a second and could slow the stops by itself.
a = src.index("        // How long the disk of the tests needs")
b = src.index("        thread::spawn(|| {\n            loop {\n                let from = std::time::Instant::now();\n                thread::sleep")
src = src[:a] + src[b:]
assert "DISK" not in src
old = 'println!("stop: {:p} {} ms {step} at {}", service, asked.elapsed().as_millis(), now());'
assert src.count(old) == 1
src = src.replace(old, 'println!("stop: {:p} {} ms {step} at {} on {:?}", service, asked.elapsed().as_millis(), now(), std::thread::current().id());')
exec(compile(src, "steps", "exec"))
change(L, [
    ("                    if let Some(process) = session.running()\n                        && self\n                            .finalize(\n",
     '                    crate::supervisor::probe_step(service, probe_from, "one terminal: noted");\n                    if let Some(process) = session.running()\n                        && self\n                            .finalize(\n'),
    ("            stop_generation(&process, grace)\n        };\n        // The right goes",
     '            stop_generation(&process, grace)\n        };\n        let probe_from = std::time::Instant::now();\n        if reason == EndReason::CoreStop {\n            crate::supervisor::probe_step(service, probe_from, "one terminal: its processes ended");\n        }\n        // The right goes'),
    ("        end_server(&process, &mut end);\n        service.control_roles.end(\n            service,\n            &session.id,\n            process.generation,\n            end.stop.unit.proves_empty(),\n        );\n        let mut store = store.lock().expect(\"store poisoned\");\n",
     '        end_server(&process, &mut end);\n        service.control_roles.end(\n            service,\n            &session.id,\n            process.generation,\n            end.stop.unit.proves_empty(),\n        );\n        if reason == EndReason::CoreStop {\n            crate::supervisor::probe_step(service, probe_from, "one terminal: server ended");\n        }\n        let mut store = store.lock().expect("store poisoned");\n        if reason == EndReason::CoreStop {\n            crate::supervisor::probe_step(service, probe_from, "one terminal: store won");\n        }\n'),
])
