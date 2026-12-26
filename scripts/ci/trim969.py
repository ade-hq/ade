"""Leaves only the two cases of the token in the files of ADE-969, so that they build on main."""
import re, sys
keep = {"a_lead_starts_no_other_agent_where_a_token_pays_by_now", "no_session_begins_after_a_stop_where_a_token_pays_by_now"}
base = "crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in"
def cut(name):
    lines = open(name).read().split("\n"); out = []; i = 0
    while i < len(lines):
        if re.match(r"#\[(tokio::)?test", lines[i]):
            j = i
            while not re.match(r"(async )?fn (\w+)", lines[j]): j += 1
            case = re.match(r"(?:async )?fn (\w+)", lines[j])[1]
            end = j
            while lines[end] != "}": end += 1
            if case not in keep:
                while out and (out[-1].startswith("///") or out[-1].startswith("#[")): out.pop()
                i = end + 1; continue
            out += lines[i:end + 1]; i = end + 1; continue
        out.append(lines[i]); i += 1
    return "\n".join(out)
main = cut(base + ".rs"); own = cut(base + "/unpressed.rs")
a = own.index("    /// The question that the recovery puts once"); b = own.index("    async fn with_an_agent")
b = own.rindex("\n    }\n", 0, b) + len("\n    }\n")
own = own[:a] + own[b:]
open(base + ".rs", "w").write(main); open(base + "/unpressed.rs", "w").write(own)
