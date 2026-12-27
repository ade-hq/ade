import sys
def edit(p,a,b):
    s=open(p).read(); assert s.count(a)==1,(p,s.count(a)); open(p,'w').write(s.replace(a,b))
L='crates/ade-core/src/pty/lifecycle/'
v=sys.argv[1]
if v=='nofollow':
    edit(L+'moves.rs','if !moved && self.manager().check_stopping().is_ok() {','if std::env::var_os("NEVER_SET").is_some() && !moved && self.manager().check_stopping().is_ok() {')
elif v=='wideclock':
    a='            // The project can stop moving its agents while this one waits.\n'
    edit(L+'managed_plan.rs',a,a+'            std::thread::sleep(std::time::Duration::from_millis(200));\n')
else: assert v=='asis'
