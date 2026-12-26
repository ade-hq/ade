# Breaks one rule of the lists of models, demands the named cases red, and restores the file.
#   python3 -I probe.py NAME          run the cases (on CI)
#   python3 -I probe.py NAME check    only compile the broken tree
import json, re, subprocess, sys, tempfile

A = "crates/ade-core/src/accounts/"
LIST = A + "model_catalog/claude_list.rs"
QUESTION = A + "claude_question.rs"
CONFORMANCE = "accounts_registry::claude_models::"

def lib(*filters):
    return ("cargo", "lib", list(filters))

def conformance():
    return ("cargo", "conformance", [CONFORMANCE])

def vitest(file):
    return ("vitest", file, [])

def browser(file, grep):
    return ("browser", file, [grep])

def webkit(file, grep):
    return ("webkit", file, [grep])

# name: (rule, changes, runs: [(command, [cases that must be red])])
PROBES = {
    "m1": ("a list counts only of an answer that proves the sign-in", [
        (A + "claude_usage.rs", "            Some(_) => {}\n            None => {\n                answer.undated",
         "            Some(_) => {\n                let client = AccountClient::ClaudeCode.definition();\n                answer.list = claude_list::parse(&bytes, client.capabilities.effort_options);\n            }\n            None => {\n                answer.undated"),
    ], [(conformance(), ["an_answer_without_a_proved_sign_in_leaves_the_kept_list_as_it_was"])]),
    "m2": ("the entries stay in the program's order", [
        (LIST, "    (!list.models.is_empty()).then_some(list)\n",
         "    list.models.sort_by(|a, b| a.id.cmp(&b.id));\n    (!list.models.is_empty()).then_some(list)\n"),
    ], [(lib("claude_list"), ["the_entries_stay_in_the_programs_order_and_the_default_is_no_entry"]),
        (conformance(), ["the_list_of_an_account_is_the_programs_own_in_its_order_and_outlives_the_core"])]),
    "m3": ("the default entry is the default row and no entry", [
        (LIST, "            list.default = resolved;\n            continue;\n",
         "            list.default = resolved.clone();\n"),
    ], [(lib("claude_list"), ["the_entries_stay_in_the_programs_order_and_the_default_is_no_entry"])]),
    "m4": ("a part of a list is no list", [
        (LIST, '        let id = entry["value"].as_str().and_then(model_id)?;\n',
         '        let Some(id) = entry["value"].as_str().and_then(model_id) else {\n            continue;\n        };\n'),
    ], [(lib("claude_list"), ["a_part_of_a_list_is_no_list"])]),
    "m5": ("the default row goes by the order of Claude Code", [
        (LIST, "        (Some(value), ..) => text(value),\n        (None, Some(value), _) => Some(value.to_owned()),\n",
         "        (_, Some(value), _) => Some(value.to_owned()),\n        (Some(value), None, _) => text(value),\n"),
    ], [(lib("claude_list"), ["the_default_row_goes_by_the_order_of_claude_code"])]),
    "m6": ("nothing is named where adehq cannot tell", [
        (LIST, 'Some("opusplan" | "opusplan[1m]") => Named::Unknown,', 'Some("opusplan[1m]") => Named::Unknown,'),
    ], [(lib("claude_list"), ["nothing_is_named_where_adehq_cannot_tell"])]),
    "m7": ("a sign-out takes the list with it", [
        (QUESTION, "        lists.remove(self.platform.paths.as_ref(), id);\n", "        let _ = (lists, id);\n"),
        (A + "model_catalog.rs", "                .lists\n                .remove(paths, &row.account.id);\n",
         "                .lists\n                .kept(paths, row);\n"),
    ], [(conformance(), ["a_sign_out_takes_the_list_with_it"])]),
    "m8": ("a reading and a start never wait for the list", [
        (A + "claude_usage.rs", "        bound: LIST_BOUND,\n        early,\n",
         "        bound: LIST_BOUND,\n        early: std::hint::black_box(false) && early,\n"),
    ], [(conformance(), ["a_reading_and_a_check_do_not_wait_for_the_list"]),
        (lib("an_agent_starts_while_the_list_of_models_is_awaited"), ["an_agent_starts_while_the_list_of_models_is_awaited"])]),
    "m9": ("who wants the folder cuts the wait for the list short", [
        (A + "whole_run.rs", "state.stopping || state.wanted.contains(folder)",
         "state.stopping || (state.wanted.contains(folder) && std::hint::black_box(false))"),
    ], [(conformance(), ["a_reading_and_a_check_do_not_wait_for_the_list"])]),
    "m10": ("the documented names stand before the first list", [
        (A + "model_catalog.rs", "                let mut rows = claude_list::documented();\n",
         "                let mut rows = claude_list::documented();\n                rows.clear();\n"),
    ], [(conformance(), ["until_a_list_is_proved_the_documented_names_stand"])]),
    "m11": ("the default row reads the project's settings", [
        (A + "model_catalog.rs", "        let project = self.catalogue_launch_directory(args, cwd)?;\n        let launch",
         "        let project = self.catalogue_launch_directory(args, cwd)?.filter(|_| false);\n        let launch"),
    ], [(conformance(), ["the_default_row_reads_the_settings_of_the_account_and_of_the_project"])]),
    "m12": ("a client that brought no list is not asked at every reading", [
        (QUESTION, "            lists.miss(row, version, now());\n", "            lists.miss(row, version, now() - 90_000_000);\n"),
    ], [(conformance(), ["a_client_that_brought_no_list_is_asked_again_only_by_a_refresh"])]),
    "m13": ("a refresh asks such a client anyway", [
        (QUESTION, "                    Models::Anyway\n", "                    Models::Waited\n"),
        (QUESTION, "    /// As `Waited`, for a refresh of the list: also of a client that brought none lately.\n",
         "    /// As `Waited`, for a refresh of the list: also of a client that brought none lately.\n    #[allow(dead_code)]\n"),
    ], [(conformance(), ["a_client_that_brought_no_list_is_asked_again_only_by_a_refresh"])]),
    "m14": ("a kept list is asked for again when it is a day old", [
        (QUESTION, "            .is_none_or(|kept| now() - kept.read_at >= claude_list::FRESH_MS)\n",
         "            .is_none()\n"),
    ], [(conformance(), ["a_kept_list_is_asked_for_again_only_when_it_is_a_day_old"])]),
    "m15": ("a client without the catalogue gets no list of the subscription", [
        (A + "models.rs", "            options.models.clear();\n", "            options.models.truncate(100_000);\n"),
    ], [(conformance(), ["the_list_of_an_account_is_the_programs_own_in_its_order_and_outlives_the_core"])]),
    "m16": ("an account under a seen policy lists no model", [
        (A + "model_catalog.rs", "        if self.claude_policy_seen(row) {\n",
         "        if self.claude_policy_seen(row) && std::hint::black_box(false) {\n"),
    ], [(lib("model_rows"), ["a_policy_that_is_seen_leaves_no_name_and_says_whose_the_models_are"])]),
    "m17": ("an account that is not asked has the documented names, and nothing to refresh", [
        (A + "model_catalog.rs", "        let not_asked = claude_usage::not_asked(row);\n",
         "        let not_asked = claude_usage::not_asked(row) && std::hint::black_box(false);\n"),
    ], [(lib("model_rows"), ["an_account_that_is_not_asked_has_the_documented_names"])]),
    "m18": ("a refused version is not offered the newest name", [
        (A + "model_catalog.rs", "model.id != claude_list::NEWEST", "model.id != claude_list::NEWEST || std::hint::black_box(true)"),
    ], [(lib("model_rows"), ["an_account_that_is_not_asked_has_the_documented_names"])]),
    "m19": ("an account under a seen policy says whose the models are", [
        (A + "model_catalog.rs", "                set_by_organization: true,\n",
         "                set_by_organization: false,\n"),
    ], [(lib("model_rows"), ["a_policy_that_is_seen_leaves_no_name_and_says_whose_the_models_are"])]),
    "m20": ("after a sign-in is confirmed, the form's refresh asks the program for its list", [
        (QUESTION, "                    Models::Anyway\n", "                    Models::Waited\n"),
        (QUESTION, "    /// As `Waited`, for a refresh of the list: also of a client that brought none lately.\n",
         "    /// As `Waited`, for a refresh of the list: also of a client that brought none lately.\n    #[allow(dead_code)]\n"),
    ], [(conformance(), ["a_sign_in_confirmed_later_trades_the_documented_names_for_the_list"])]),
    "u1": ("an entry is named by the version behind its launch name", [
        ("ui/src/clients/model-entry.ts", "  const version = entry.resolved_id;\n", "  const version = entry.id;\n"),
    ], [(vitest("model-entry"), ["an entry is named by the version behind its launch name"])]),
    "u2": ("a model is found by the version behind a launch name", [
        ("ui/src/clients/model-entry.ts", "models.find((entry) => entry.resolved_id === model)", "models.find((entry) => entry.id === model)"),
    ], [(vitest("model-entry"), ["a model is found by its own name or by the version behind it"])]),
    "u3": ("the open list is polled while the documented names stand", [
        ("ui/src/clients/model-options.ts", '        source === "documented";\n', "        false;\n"),
    ], [(vitest("model-options"), ["only the visible Model menu polls documented and never refreshes from a tick"])]),
    "u4": ("the form says that the organization sets the models", [
        ("ui/src/clients/ModelPicker.tsx", "    if (list.set_by_organization) return text.organization;\n", ""),
    ], [(browser("role-tab.spec.ts", "says where the names come from, organization"),
         ["says where the names come from, organization, in en", "says where the names come from, organization, in ru"])]),
    "u5": ("the pick rule form says it too", [
        ("ui/src/core/PickRuleForm.tsx", "    const label = catalog.set_by_organization\n",
         "    const label = catalog.set_by_organization && catalog.source\n"),
    ], [(browser("pick-policy.spec.ts", "suggestions are organization"),
         ["keeps manual rules when suggestions are organization in en", "keeps manual rules when suggestions are organization in ru"])]),
    "u6": ("the documented names are said to be from the documentation, not to be old", [
        ("ui/src/clients/ModelPicker.tsx", '    if (from === "documented") return text.documented;\n',
         '    if (from === "documented") return text.cached;\n'),
    ], [(browser("role-tab.spec.ts", "says where the names come from, documented"),
         ["says where the names come from, documented, in en", "says where the names come from, documented, in ru"])]),
    "m21": ("a refresh that brought no list is said to have failed", [
        (A + "model_catalog.rs", "                catalog.error = Some(Why::SourceFailed);\n", ""),
    ], [(conformance(), ["a_client_that_brought_no_list_is_asked_again_only_by_a_refresh"])]),
    "u7": ("a refused refresh keeps the list, whatever refused it short of revocation", [
        ("ui/src/clients/model-options.ts", "        const options = revoked ? undefined : previous;\n",
         "        const options =\n          !revoked && [\"too_many_requests\", \"not_ready\", \"timeout\"].includes((error as CoreError).code)\n            ? previous\n            : undefined;\n"),
    ], [(vitest("model-options"), ['a refused refresh of a claude_code list from documented leaves it standing, unless access is revoked', 'a refused refresh of a claude_code list from vendor_client leaves it standing, unless access is revoked', 'a refused refresh of a codex list from vendor_cache leaves it standing, unless access is revoked'])]),
    'r1': ('a press that is refused is said', [('ui/src/clients/model-options.ts', '        if (mode === "force" && !revoked)\n', '        if (mode === "force" && !revoked && !previous)\n')], [(vitest('model-options'), ['a pressed refresh that fails is said until the next press or a refresh that succeeds', 'a pressed refresh that fails after the menu closed is still said'])]),
    'r2': ('a refresh on opening says nothing', [('ui/src/clients/model-options.ts', '        if (mode === "force" && !revoked)\n', '        if (!revoked)\n')], [(vitest('model-options'), ['a refresh on opening that fails says nothing, and leaves what a press said'])]),
    'r3': ('the next press takes the sentence away', [('ui/src/clients/model-options.ts', '      if (mode === "force") failedPress = undefined;\n      publish({', '      publish({')], [(vitest('model-options'), ['a pressed refresh that fails is said until the next press or a refresh that succeeds'])]),
    'r4': ('a later refresh that succeeds takes it away', [('ui/src/clients/model-options.ts', '        if (notice === "refreshed") failedPress = undefined;\n        else if (\n', '        if (\n')], [(vitest('model-options'), ['a refresh on opening that fails says nothing, and leaves what a press said'])]),
    'r5': ('a list read later takes it away', [('ui/src/clients/model-options.ts', '      if (next.options && listAt !== failedPress?.listAt)\n        failedPress = undefined;\n', '')], [(vitest('model-options'), ['with nothing kept a failed press is said until a list comes'])]),
    'r6': ('it is said also when the menu closed meanwhile', [('ui/src/clients/model-options.ts', '        if (mode === "force" && !revoked)\n', '        if (mode === "force" && !revoked && modelOpen)\n')], [(vitest('model-options'), ['a pressed refresh that fails after the menu closed is still said'])]),
    'r7': ('a sign-out and a policy keep their own words', [('ui/src/clients/model-options.ts', '    !!list?.set_by_organization ||\n    list?.error === "auth_required" ||\n    list?.error === "access_denied"\n', '    !list\n')], [(vitest('model-options'), ['a sign-out in answer to a press has words of its own', 'a policy in answer to a press has words of its own'])]),
    'b1': ('the sentence stands on the screen', [('ui/src/clients/ModelPicker.tsx', '          {props.live?.unrefreshed() ? text.refreshFailed : ""}\n', '          {""}\n')], [(browser('start-account.spec.ts', 'A refused refresh is said beside the button, which stays, over the documented names at 800'), ['A refused refresh is said beside the button, which stays, over the documented names at 800, ru', 'A refused refresh is said beside the button, which stays, over the documented names at 800, en'])]),
    'b2': ('a screen reader hears it once', [('ui/src/clients/ModelPicker.tsx', '{props.live?.unrefreshed() ? "" : refreshNotice()}', '{refreshNotice()}')], [(browser('start-account.spec.ts', 'A refused refresh is said beside the button, which stays, over the documented names at 800'), ['A refused refresh is said beside the button, which stays, over the documented names at 800, ru', 'A refused refresh is said beside the button, which stays, over the documented names at 800, en'])]),
    'b3': ('the sentence moves no button and takes no row', [('ui/src/clients/model-picker.css', '.dropdown[data-open] .model-catalog-status > :first-child {\n  flex-basis: 100%;\n}\n', '')], [(browser('start-account.spec.ts', 'A refused refresh is said beside the button, which stays, over a list read today at 800'), ['A refused refresh is said beside the button, which stays, over a list read today at 800, ru', 'A refused refresh is said beside the button, which stays, over a list read today at 800, en'])]),
    'g1': ('numbers that come late are handed over before the deadline', [('crates/ade-core/src/accounts/whole_run.rs', ' || Instant::now() + more.after + more.bound + LEAVES >= until', '')], [(conformance(), ['a_check_has_the_numbers_that_come_shortly_before_its_deadline', 'a_refresh_has_the_numbers_that_come_shortly_before_its_deadline'])]),
    'g2': ('a check takes a proved answer that came early', [('crates/ade-core/src/accounts/claude_question.rs', '                Asked::Said(Some(Said::Fresh), None) => return Ok(Some(by_answer(at))),\n', '')], [(conformance(), ['a_check_has_the_numbers_that_come_shortly_before_its_deadline'])]),
    'g3': ('a sign-in drops the list of before', [('crates/ade-core/src/accounts/sign_in.rs', '            self.forget_claude_models(&row.account.id);\n', '')], [(conformance(), ['a_sign_in_in_the_same_folder_drops_the_list_and_the_miss_of_before'])]),
    'g4': ('and the remembered miss', [('crates/ade-core/src/accounts/model_catalog/claude_list.rs', '        self.misses().remove(id);\n', '')], [(conformance(), ['a_sign_in_in_the_same_folder_drops_the_list_and_the_miss_of_before'])]),
    'g5': ('no refusal stands beside the line about the network', [('ui/src/clients/model-options.ts', 'return list?.status === "offline" && list.source !== "ade_builtin";', 'return false;')], [(vitest('model-options'), ['a list that says there is no network says no refusal beside it', 'a refusal gives way when a read of the same list says there is no network'])]),
    'f1': ('an edge that hides rows fades', [('ui/src/shell/dropdown.css', '  background: linear-gradient(transparent, var(--surface-raised));\n', '')], [(browser('start-account.spec.ts', 'The model list fades at an edge that hides rows, and only there'), ['The model list fades at an edge that hides rows, and only there'])]),
    'f2': ('a row marked by the keys stands clear of the fade', [('ui/src/shell/Dropdown.tsx', 'props.tail ? fade : 0,', 'props.tail ? 0 : 0,')], [(browser('start-account.spec.ts', 'The model list fades at an edge that hides rows, and only there'), ['The model list fades at an edge that hides rows, and only there'])]),
    'f3': ('a list seen whole has no fade', [('ui/src/shell/Dropdown.tsx', 'below > sliver', 'below > -1000')], [(browser('start-account.spec.ts', 'A model list seen whole has no fade'), ['A model list seen whole has no fade'])]),
    'h1': ('a failed end after the second question takes nothing back', [('crates/ade-core/src/accounts/whole_run.rs', '    let code = if proof.is_some() { Some(0) } else { code };\n', '')], [(conformance(), ['what_the_first_answer_proved_counts_when_the_client_then_fails'])]),
    'h2': ('what stood when the sign-in was proved is the answer', [('crates/ade-core/src/accounts/claude_usage.rs', 'let first = &bytes[..length.min(bytes.len())];', 'let first = &bytes[..]; let _ = length;')], [(conformance(), ['what_the_first_answer_proved_counts_when_the_client_then_fails'])]),
    'h3': ('a model call counts wherever it stands', [('crates/ade-core/src/accounts/claude_usage.rs', 'outcome: match parse_control(code, &bytes) {', 'outcome: match parse_control(code, first) {')], [(conformance(), ['a_model_call_after_the_first_answer_still_stops_the_questions'])]),
    'k1': ('a list with rows below ends mid row', [('ui/src/clients/ModelPicker.tsx', '          cutRow\n', '')], [(webkit('start-account.spec.ts', 'ends in the middle|is cut when rows come|stand whole in a cut list'), ['A model list with rows below ends in the middle of one at 800', 'A model list with rows below ends in the middle of one at 1440', 'A model list is cut when rows come while it is open, and not before', 'The chosen model and each row the keys mark stand whole in a cut list'])]),
    'k2': ('the row after the revealed one shows its half', [('ui/src/shell/Dropdown.tsx', 'const end = half - start <= list.clientHeight ? half : row.bottom;', 'const end = row.bottom; void half;')], [(webkit('start-account.spec.ts', 'stand whole in a cut list'), ['The chosen model and each row the keys mark stand whole in a cut list'])]),
    'k3': ('a whole list is left alone', [('ui/src/shell/Dropdown.tsx', 'if ((rows.at(-1) ?? 0) > box.height) {', 'if (rows.length > 0) {')], [(webkit('start-account.spec.ts', 'is cut when rows come'), ['A model list is cut when rows come while it is open, and not before'])]),
    'k4': ('rows that come while it is open are cut too', [('ui/src/shell/Dropdown.tsx', 'if (shown) refit();', 'void refit;')], [(webkit('start-account.spec.ts', 'is cut when rows come'), ['A model list is cut when rows come while it is open, and not before'])]),
    'j1': ('a list that comes after its check stored is kept', [('crates/ade-core/src/accounts/claude_question.rs', '                || current.account.sign_in.state == SignInState::SignedIn\n                    && answer\n                        .read_at\n                        .is_some_and(|given| !self.accounts.proofs.before_login(&current, given)))', ')')], [(conformance(), ['a_list_that_comes_after_an_early_answer_is_kept'])]),
    'm1': ('only a marked row that was whole is brought back', [('ui/src/shell/Dropdown.tsx', 'if (whole && !seen.has(marked)) {', 'if (whole || !seen.has(marked)) {')], [(browser('start-account.spec.ts', 'A refresh leaves a scrolled model list where the person looks'), ['A refresh leaves a scrolled model list where the person looks']), (webkit('start-account.spec.ts', 'A refresh leaves a scrolled model list where the person looks'), ['A refresh leaves a scrolled model list where the person looks'])]),
    'm2': ('the first row seen stays where it was', [('ui/src/shell/Dropdown.tsx', 'list.scrollTop += row.top - list.getBoundingClientRect().top - top;', 'void top;')], [(browser('start-account.spec.ts', 'A refresh leaves a scrolled model list where the person looks'), ['A refresh leaves a scrolled model list where the person looks']), (webkit('start-account.spec.ts', 'A refresh leaves a scrolled model list where the person looks'), ['A refresh leaves a scrolled model list where the person looks'])]),
    'm3': ('the place is back before the scroll of the new rows is heard', [('ui/src/shell/Dropdown.tsx', 'if (shown) refit();', 'if (shown) requestAnimationFrame(refit);')], [(webkit('start-account.spec.ts', 'A refresh leaves a scrolled model list where the person looks'), ['A refresh leaves a scrolled model list where the person looks'])]),
    'n1': ('the menu stops under the heading', [('ui/src/shell/Dropdown.tsx', 'if (bar.top <= edge + 1) edge = Math.max(edge, bar.bottom);', 'void bar;')], [(webkit('start-account.spec.ts', "A model menu that does not fit under its field opens above it, under the project's heading @webkit"), ["A model menu that does not fit under its field opens above it, under the project's heading @webkit"])]),
    'n2': ('the side is chosen once', [('ui/src/shell/Dropdown.tsx', '? footerUp\n', '? fitsAbove()\n')], [(webkit('start-account.spec.ts', 'A model menu keeps the side it opened on @webkit'), ['A model menu keeps the side it opened on @webkit'])]),
    'n3': ('a menu that does not fit opens above', [('ui/src/shell/Dropdown.tsx', 'footerUp = fitsAbove();', 'footerUp = false;')], [(webkit('start-account.spec.ts', "A model menu that does not fit under its field opens above it, under the project's heading @webkit"), ["A model menu that does not fit under its field opens above it, under the project's heading @webkit"])]),
    'n4': ('a menu that fits stays under', [('ui/src/shell/Dropdown.tsx', 'footerUp = fitsAbove();', 'footerUp = !props.anchored && !!props.footer;')], [(webkit('start-account.spec.ts', 'A model menu that fits under its field opens there @webkit'), ['A model menu that fits under its field opens there @webkit'])]),
    'n5': ('on a phone the footer stands over the dimming', [('ui/src/clients/model-picker.css', '    z-index: 40;\n    inset: auto;\n', '    inset: auto;\n')], [(browser('start-account.spec.ts', 'A refused refresh is said.*at 390'), ['A refused refresh is said beside the button, which stays, over'])]),
    'n6': ('the footer is brought in view after it has left the popup', [('ui/src/shell/Dropdown.tsx', 'popup?.scrollIntoView({ block: "nearest", inline: "nearest" });', 'void popup;')], [(webkit('start-account.spec.ts', 'A refused refresh is said.*at 390'), ['A refused refresh is said beside the button, which stays, over'])]),
    'n7': ('a heading stays one when the field is behind it', [('ui/src/shell/Dropdown.tsx', 'if (node && !node.contains(button ?? null))', 'if (node && node.getBoundingClientRect().bottom <= field.top)')], [(webkit('start-account.spec.ts', 'A model menu keeps the side it opened on @webkit'), ['A model menu keeps the side it opened on @webkit'])]),
    'n8': ('a list with no room is not drawn', [('ui/src/clients/model-picker.css', '  visibility: var(--dropdown-shown, visible);\n', '')], [(webkit('start-account.spec.ts', 'A model menu keeps the side it opened on @webkit'), ['A model menu keeps the side it opened on @webkit'])]),
    'n9': ('a thing fixed in the middle of the way is no heading', [('ui/src/shell/Dropdown.tsx', 'if (bar.top <= edge + 1) edge =', 'edge =')], [(webkit('start-account.spec.ts', 'Something fixed in the middle of the way takes no room from a model list above its field @webkit'), ['Something fixed in the middle of the way takes no room from a model list above its field @webkit'])]),
    'n10': ('no strip: hidden until a whole row fits', [('ui/src/shell/Dropdown.tsx', 'rowAt(active())?.offsetHeight ?? 0,', '0,')], [(webkit('start-account.spec.ts', 'A model menu keeps the side it opened on @webkit'), ['A model menu keeps the side it opened on @webkit'])]),
    'n11': ('the first row is never cut', [('ui/src/shell/Dropdown.tsx', '        .slice(1)\n', '')], [(webkit('start-account.spec.ts', 'A model menu keeps the side it opened on @webkit'), ['A model menu keeps the side it opened on @webkit'])]),
    'n12': ('keys choose no row that nobody sees', [('ui/src/shell/Dropdown.tsx', 'place()["--dropdown-shown"] === "hidden" &&', 'false &&')], [(webkit('start-account.spec.ts', 'A model menu keeps the side it opened on @webkit'), ['A model menu keeps the side it opened on @webkit'])]),
    'n13': ('the plate is no wider or lower than the footer', [('ui/src/clients/model-picker.css', '    background: var(--surface-raised);\n  }\n\n  /* As under', '    background: var(--surface-raised);\n    box-shadow: 0 var(--space-2) 0 var(--space-2) var(--surface-raised);\n  }\n\n  /* As under')], [(webkit('start-account.spec.ts', 'On a phone the footer under a menu above its field stays where it stood, no wider than the list and clear of the next field @webkit'), ['On a phone the footer under a menu above its field stays where it stood, no wider than the list and clear of the next field @webkit'])]),
    'n14': ('opening moves nothing under a phone field', [('ui/src/clients/model-picker.css', '    flex-basis: auto;\n  }\n}', '  }\n}')], [(webkit('start-account.spec.ts', 'On a phone the footer under a menu above its field stays where it stood, no wider than the list and clear of the next field @webkit'), ['On a phone the footer under a menu above its field stays where it stood, no wider than the list and clear of the next field @webkit'])]),
}

def test(command, check):
    """The names of the red cases, or None where nothing ran."""
    kind, target, filters = command
    if kind == "vitest":
        if check:
            return set()
        with tempfile.NamedTemporaryFile(suffix=".json") as out:
            subprocess.run(["npx", "vitest", "run", "--config", "ui/vite.config.ts", target,
                            "--reporter=default", "--reporter=json", f"--outputFile={out.name}"])
            report = json.load(open(out.name))
        return {case["title"] for file in report["testResults"] for case in file["assertionResults"]
                if case["status"] == "failed"}
    if kind in ("browser", "webkit"):
        project = "chromium" if kind == "browser" else "webkit"
        if check:
            return set()
        subprocess.run(["bun", "run", "build"], check=True)
        done = subprocess.run(["bun", "run", "e2e:browser", f"--project={project}", "--reporter=list", target, "-g", filters[0]],
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        print(done.stdout, flush=True)
        lines = re.findall(r"^\s*✘\s+\d+ .*?› (.+?)(?: \([0-9.]+m?s\))?$", done.stdout, re.M)
        return {line.split(" › ")[-1] for line in lines} if lines else None
    args = ["cargo", "test", "--locked", "-p", "ade-core", "--features", "sandbox"]
    args += ["--lib"] if target == "lib" else [f"--test={target}"]
    if check:
        subprocess.run(["cargo", "check", "--locked", "-p", "ade-core", "--all-targets", "--features", "sandbox"], check=True)
        return set()
    done = subprocess.run(args + ["--no-fail-fast", "--", *filters], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(done.stdout, flush=True)
    if "test result:" not in done.stdout:
        return None
    return {name.split("::")[-1] for name in re.findall(r"^test (\S+) \.\.\. FAILED$", done.stdout, re.M)}

name, check = sys.argv[1], sys.argv[2:] == ["check"]
rule, changes, runs = PROBES[name]
print(f"{name}: {rule}", flush=True)
before = {}
for path, old, new in changes:
    text = open(path).read()
    before.setdefault(path, text)
    assert text.count(old) == 1, (name, path, old, text.count(old))
    open(path, "w").write(text.replace(old, new))
missing = []
try:
    for command, cases in runs:
        red = test(command, check)
        if check:
            continue
        for case in cases:
            if red is not None and any(title.startswith(case) for title in red):
                print(f"RED AS DEMANDED: {name} {case} ... FAILED", flush=True)
            else:
                missing.append(case)
finally:
    for path, text in before.items():
        open(path, "w").write(text)
if missing:
    sys.exit(f"{name}: not red: {', '.join(missing)}")
