import re
p='crates/ade-core/src/pty/lifecycle/managed_plan.rs'
s=open(p).read()
s,n=re.subn(r'(            crate::tasks::ended::account_follows(?:_at)?\(service, store, &block\.terminal_id(?:, at)?\);\n        \}\n    \}\n    Ok\(ended\))',r'            std::thread::sleep(std::time::Duration::from_millis(330));\n\1',s)
assert n==1; open(p,'w').write(s)
