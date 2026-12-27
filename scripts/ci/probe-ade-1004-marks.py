import sys
root = sys.argv[1] if len(sys.argv) > 1 else "."
def change(name, *pairs):
    path = f"{root}/{name}"
    text = open(path, encoding="utf8").read()
    for old, new in pairs:
        assert text.count(old) == 1, (name, text.count(old), old)
        text = text.replace(old, new)
    open(path, "w", encoding="utf8").write(text)
AT = "crate::supervisor::now() % 1_000_000"
change("crates/ade-core/src/accounts/whole_run.rs",
    ("            let mut proof = None;\n",
     f'            let (what, begun_at) = (format!("{{:?}} in {{}}", spec.args, turn.folder.display()), Instant::now());\n'
     f'            eprintln!("MARK {{}} client begins: {{what}}, cut {{}}, beside {{}}", {AT}, turn.cut, turn.beside);\n'
     "            let mut proof = None;\n"),
    ("            let ended = tx.send(Run::Ended(output, proof, turn));\n",
     f'            eprintln!("MARK {{}} client ended: {{what}}, after {{:?}}, stopping {{}}, code {{:?}}", {AT}, begun_at.elapsed(), turn.folders.stops(), output.as_ref().map(|output| output.code));\n'
     "            let ended = tx.send(Run::Ended(output, proof, turn));\n"),
    ("        (!state.taken.is_empty()).then_some(AccountClient::ClaudeCode)\n",
     f'        eprintln!("MARK {{}} who still runs: taken {{:?}}, beside {{:?}}, introduced {{:?}}", {AT}, state.taken, state.beside, state.introduced);\n'
     "        (!state.taken.is_empty()).then_some(AccountClient::ClaudeCode)\n"),
    ("        self.state.lock().expect(\"folders poisoned\").stopping = true;\n",
     f'        eprintln!("MARK {{}} the stop begins", {AT});\n'
     "        self.state.lock().expect(\"folders poisoned\").stopping = true;\n"))
change("crates/ade-core/src/ipc/control/tests.rs",
    ("""                            && matches!(ctx.sleep(Duration::from_millis(10)), Ok(None))
                        {
                        }
""",
     f"""                            && matches!(ctx.sleep(Duration::from_millis(10)), Ok(None))
                        {{
                        }}
                        eprintln!("MARK {{}} the silent status leaves: the file says {{:?}}, the process {{:?}}", {AT}, fs::read_to_string(&named), ctx.sleep(Duration::ZERO));
"""))
