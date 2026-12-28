import fs from "node:fs";

const [reader, scene] = process.argv.slice(2);

function addPrint(file, anchor, added) {
  const source = fs.readFileSync(file, "utf8");
  if (source.split(anchor).length !== 2) {
    throw new Error(`Expected one diagnostic anchor in ${file}`);
  }
  fs.writeFileSync(file, source.replace(anchor, anchor + added));
}

addPrint(
  reader,
  "        let asked = now();\n        let look: Look = {",
  "\n            #[cfg(test)]\n" +
    '            eprintln!("Claude quota question at {asked} ms\\n{}", std::backtrace::Backtrace::force_capture());',
);
addPrint(
  scene,
  "    let client = Stays::install(&mut core, (vendor_used, next_reset), Told::Ago(0));",
  '\n    eprintln!("post-reset case: new fixture installed at {} ms", now());',
);
const source = fs.readFileSync(scene, "utf8");
const spawn = "                    _ => {\n                        let session = args";
if (source.split(spawn).length !== 2) throw new Error("Fixture launch anchor missing");
const question = '                    ["--safe-mode", ..] => double.answers(&ctx),';
if (source.split(question).length !== 2) throw new Error("Fixture question anchor missing");
fs.writeFileSync(
  scene,
  source
    .replace(
      question,
      '                    ["--safe-mode", ..] => {\n                        eprintln!("post-reset case: fixture received quota command at {} ms", now());\n                        double.answers(&ctx);\n                    }',
    )
    .replace(
      spawn,
      '                    _ => {\n                        eprintln!("post-reset case: fixture launch at {} ms", now());\n                        let session = args',
    ),
);
