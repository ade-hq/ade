# Probe only: four mends taken out, each held by a case of its own.
import subprocess

def edit(p, old, new):
    s = open(p, encoding='utf-8').read()
    assert s.count(old) == 1, (p, old[:60], s.count(old))
    open(p, 'w', encoding='utf-8', newline='').write(s.replace(old, new))

src = 'crates/ade-core/src/'
# r1 B2: the standing agents as they were before the finding.
subprocess.run(['git', 'checkout', '748f5511a', '--', src + 'pty/standing.rs'], check=True)
# r1 B1: the account that was found ready is not read again.
edit(src + 'pty/lifecycle/gates.rs',
     '&& still_ready(store, &target.project, found)?', '&& !found.is_empty()')
# r2 B2: a new end of the bound is not compared.
edit(src + 'tasks/ended/own.rs',
     'ended.bound_holds, ended.until.clone()))', 'ended.bound_holds, ended.until.clone().filter(|_| false)))')
# The kept try: every line sent for a reset counts again, as before the mend.
edit(src + 'supervisor/duty.rs',
     'store.told_standing_after(&episode.role_id, account, since)?',
     'store.restarted_after(&episode.role_id, since)?')
