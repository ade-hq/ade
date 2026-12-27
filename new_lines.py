# Probe only: the lines proposed in list (a), to see them run before the PM's word. Nothing of it is on the task's branch.
import re, sys
at = "crates/ade-core/src/ipc/control/tests/account_plan/"
def change(file, pairs):
    text = open(at + file, newline="", encoding="utf-8").read()
    for old, new in pairs:
        assert text.count(old) == 1, (file, text.count(old), old)
        text = text.replace(old, new)
    open(at + file, "w", newline="", encoding="utf-8").write(text)
if "leaves" in sys.argv:
    change("standing/goes_on.rs", [("folders.wait_idle(BOUND)", "folders.wait_idle(Duration::from_secs(40))")])
    sys.exit()
change("paid_sign_in.rs", [
    # The client that is only introduced is a run of its own, whatever its limits say.
    ("                _ if claude_answers::asked(&args) => match told {\n",
     "                [\"mcp\", \"serve\"] => claude_answers::answer(&ctx),\n                _ if claude_answers::asked(&args) => match told {\n"),
    # A plan of an organisation is signed in as every plan.
    ("                    let method = of_this.as_deref().unwrap_or(method);\n",
     "                    let method = of_this.as_deref().unwrap_or(method);\n                    let method = if method == ORGANISATION { \"claude.ai\" } else { method };\n"),
])
change("paid_sign_in/unpressed.rs", [
    ("    for (what, settings, starts) in [\n        (\"a stored token\", None, true),\n",
     "    for (what, settings, starts) in [\n        (\"a stored token\", None, false),\n        (\"a token that the client names\", None, true),\n"),
    ("        case.since_the_reading(&case.own, Now::Key);\n        stands(&case.core, &case.own, TOKEN);\n        if let Some((whose, settings)) = settings {\n",
     "        let names_it = what == \"a token that the client names\";\n        case.since_the_reading(&case.own, if names_it { Now::Token } else { Now::Key });\n        stands(&case.core, &case.own, TOKEN);\n        if let Some((whose, settings)) = settings {\n"),
    ("    for now_stands in [Now::Key, Now::ProjectKey] {\n        let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;\n        fs::write(case.own.home.join(\"remote-settings.json\"), \"{}\").unwrap();\n",
     "    for now_stands in [Now::Key, Now::ProjectKey, Now::Silent, Now::Plan] {\n        let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;\n        fs::write(case.own.home.join(\"remote-settings.json\"), \"{}\").unwrap();\n"),
    ("        if now_stands == Now::Key {\n            assert_account(ok(&answer), &case.own);\n            assert_eq!(case.launched().session, role.launch.session);\n        } else {\n            case.refused(&answer, now_stands);\n",
     "        if now_stands == Now::Plan {\n            assert_account(ok(&answer), &case.own);\n            assert_eq!(case.launched().session, role.launch.session);\n        } else {\n            case.refused(&answer, now_stands);\n"),
    ("    for now_stands in [Now::Key, Now::ProjectKey] {\n        let case = Case::new(AccountClient::ClaudeCode).await;\n        case.since_the_reading(&case.own, now_stands);\n        on_a_plan_without_numbers(&case.core, &case.own, false);\n",
     "    for now_stands in [Now::Key, Now::ProjectKey, Now::Silent, Now::Plan] {\n        let case = Case::new(AccountClient::ClaudeCode).await;\n        case.since_the_reading(&case.own, now_stands);\n        on_a_plan_without_numbers(&case.core, &case.own, false);\n"),
    ("        assert_eq!(answer.is_ok(), now_stands == Now::Key, \"{answer:?}\");\n",
     "        assert_eq!(answer.is_ok(), now_stands == Now::Plan, \"{answer:?}\");\n"),
    ("            assert_eq!(case.own.home.join(GAVE_UNREAD).exists(), !blocked);\n",
     "            let asked = !blocked && ade_platform::host_os() != ade_platform::HostOs::Windows;\n            assert_eq!(case.own.home.join(GAVE_UNREAD).exists(), asked);\n"),
])
change("standing/limit_move/before_stop/unasked.rs", [
    ("        assert_eq!(left_out(&core, &role).await, key);\n        assert_eq!(handovers(&core), 0, \"a handover was begun\");\n",
     "        let key = (key.0, json!(\"billing_route_unknown\"));\n        assert_eq!(left_out(&core, &role).await, key);\n        assert_eq!(handovers(&core), 0, \"a handover was begun\");\n"),
])
# These run on Windows too. Two others keep their return: only the answer about the limits brings
# new numbers, or names a plan of an organisation, and nobody asks for it there.
file = at + "paid_sign_in/unpressed.rs"
text = open(file, newline="", encoding="utf-8").read()
block = re.compile(r"    if ade_platform::host_os\(\) == ade_platform::HostOs::Windows \{\n(?:        //[^\n]*\n)*        return;\n    \}\n")
stay = {"an_old_reading_beside_a_silent_client_is_asked_for_again", "on_a_plan_of_an_organisation_the_persons_word_on_extra_charges_decides"}
gone = []
def drop(found):
    name = re.findall(r"async fn (\w+)\(", text[: found.start()])[-1]
    if name in stay: return found.group(0)
    gone.append(name); return ""
text2 = block.sub(drop, text)
assert len(gone) == 13, gone
arm = re.compile(r"        // Claude Code is never asked there[^\n]*\n        AccountClient::ClaudeCode if [^\n]*\n            &\[Now::ProjectKey, Now::Plan\]\n        \}\n")
text2, n = arm.subn("", text2); assert n == 1
open(file, "w", newline="", encoding="utf-8").write(text2)
print("RUN ON WINDOWS TOO:", *gone, sep="\n  ")
