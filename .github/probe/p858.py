import subprocess, sys

def edit(p, old, new):
    s = open(p, encoding='utf-8').read()
    assert s.count(old) == 1, (p, old[:60], s.count(old))
    open(p, 'w', encoding='utf-8', newline='').write(s.replace(old, new))

part = sys.argv[1]
src = 'crates/ade-core/src/'
if part == 'red':
    # The product code of the findings as it was before them; the ask is still traced.
    files = ['agents/standing.rs', 'pty/lifecycle/gates.rs', 'pty/lifecycle/roles.rs',
             'pty/standing.rs', 'tasks/ended.rs', 'tasks/ended/own.rs', 'wire/tasks.rs']
    subprocess.run(['git', 'checkout', '748f5511a', '--'] + [src + f for f in files], check=True)
    edit(src + 'pty/lifecycle/gates.rs',
         'fn ask_anew(service: &Arc<Service>, account: String) {\n',
         'fn ask_anew(service: &Arc<Service>, account: String) {\n    service.trace("account.ready_asked");\n')
if part == 'unguarded':
    edit(src + 'pty/standing.rs', '''        if store
            .restarted_after(&binding.role_id, reset)
            .map_err(store_failure)?
        {
            return Ok(Some(Obstacle::AlreadyRestarted));
        }
''', '')
