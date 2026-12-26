import sys

p = 'crates/ade-core/src/supervisor/duty.rs'
s = open(p).read()
if sys.argv[1] == 'asked':
    p = 'crates/ade-core/src/pty/lifecycle/roles/recovery.rs'
    s = open(p).read()
    old = '            || duty::cannot_be_asked(&account)\n            || spare'
    assert s.count(old) == 1
    s = s.replace(old, '            || spare')
elif sys.argv[1] == 'count':
    old = 'if store.launches_of(&episode.id)? == MAX_ATTEMPTS\n        && room_since_it_was_left'
    assert s.count(old) == 1
    s = s.replace(old, 'if room_since_it_was_left')
else:
    a = s.index('let kept = reason == "limit"')
    b = s.index('if kept {', a)
    s = s[:a] + 'let kept = only_the_kept_try_is_left(store, &episode)?;\n        ' + s[b:]
open(p, 'w').write(s)
