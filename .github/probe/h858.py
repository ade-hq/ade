# Probe only: the set-up hunk of one old case in its variants, and a try without a time allowed.
import sys

def edit(p, old, new):
    s = open(p, encoding='utf-8').read()
    assert s.count(old) == 1, (p, old[:60], s.count(old))
    open(p, 'w', encoding='utf-8', newline='').write(s.replace(old, new))

variant = sys.argv[1]
src = 'crates/ade-core/src/'
case = src + 'ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset.rs'

head = '''        of_an_organisation(&pair.first, settings);
        nowhere_to_go(&core, &pair, false, None);
        under_lock(&core, || full_with_no_reset(&core, &pair.first));
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        two_looks(&core).await;
'''
stop = '''        // The person's share stops it: the vendor's window alone stops no agent that nothing starts
        // again (ADE-858). A share of nothing names no end.
        nowhere_to_go(&core, &pair, false, Some(0));
        under_lock(&core, || full_with_no_reset(&core, &pair.first));
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
'''
lift = '''        // The share is lifted again: what holds a try back is the window with no time.
        nowhere_to_go(&core, &pair, false, None);
'''
ceiling = '''        nowhere_to_go(&core, &pair, false, None);
        let bound = "UPDATE accounts SET limit_ceiling_percent = 100 WHERE id = ?1";
        under_lock(&core, || {
            assert_eq!(core.db().execute(bound, [&pair.first.id]).unwrap(), 1);
        });
        under_lock(&core, || full_with_no_reset(&core, &pair.first));
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        two_looks(&core).await;
'''
first = '        of_an_organisation(&pair.first, settings);\n'
tail = '        two_looks(&core).await;\n'
if variant in ('hunk', 'hunk-timeless'):
    edit(case, head, first + stop + lift + tail)
elif variant == 'kept-timeless':
    edit(case, head, first + stop + tail)
elif variant in ('ceiling', 'ceiling-timeless'):
    edit(case, head, ceiling)

if variant.endswith('timeless'):
    # A try without a time is allowed: no time awaited counts as a time that has passed, and a
    # window that names none counts as over.
    edit(src + 'pty/lifecycle/roles/recovery.rs', '''                None => false,
            }
        };
        let account = if by_time {''', '''                None => duty::may_start_by_time(&account),
            }
        };
        let account = if by_time {''')
    edit(src + 'supervisor/duty.rs',
         'if let Some(end) = window_end(&window, read).filter(|end| *end <= at) {',
         'if let Some(end) = window_end(&window, read).filter(|end| *end <= at || window.resets_at.is_none()) {')

# What the recovery awaits, printed: of the reading, of the mark and of the stop.
edit(src + 'supervisor/duty.rs', '''    if closed.is_some() {
        return Ok(closed);
    }''', '''    eprintln!(
        "AWAITED closed {closed:?} mark {:?} stop {:?}",
        store.recovery_mark(&episode.terminal_id, episode.generation)?.resets_at,
        store
            .claude_generation(&episode.terminal_id, episode.generation)?
            .and_then(|adapter| adapter.binding.gate_stop)
            .map(|stop| (stop.gate, stop.resets_at))
    );
    if closed.is_some() {
        return Ok(closed);
    }''')
