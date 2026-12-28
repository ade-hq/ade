def r(p,a,b):
    s=open(p,encoding='utf8').read(); assert s.count(a)==1,(p,s.count(a),a); open(p,'w',encoding='utf8').write(s.replace(a,b))
arm='std::env::var("ARM").unwrap_or_default()'
c='crates/ade-core/src/'
# a gate named by ARM gets no answer
r(c+'pty/mod.rs','if matches!(terminal.state, State::Exited | State::Lost) && binding.gate_stop.is_some()\n',f'if matches!(terminal.state, State::Exited | State::Lost) && binding.gate_stop.as_ref().is_some_and(|stop| format!("{{:?}}", stop.gate) != {arm})\n')
# a changed ceiling is no reason to look at the stopped tabs
r(c+'tasks/ended/way_on.rs','        account.account.limit_ceiling_percent,\n',f'        account.account.limit_ceiling_percent.filter(|_| {arm} != "no_terms"),\n')
# a status line looks for stops at the subscription limit alone
r(c+'store/entities.rs','            params![account, from, to],\n            |row| row.get(0),\n        )?)\n',f'''            params![account, from, to],
            |row| row.get(0),
        )? && ({arm} != "vendor_only" || self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM generations WHERE json_extract(launch, '$.adapter.binding.gate_stop.gate') = 'vendor_limit')",
            [],
            |row| row.get(0),
        )?))
''')
# a raised bound is not told
r(c+'pty/lifecycle/managed_plan.rs','since == SinceStop::Raised))\n',f'since == SinceStop::Raised && {arm} != "not_lifted"))\n')
# the tabs that are looked at are those at the subscription limit alone
r(c+'store/entities.rs',"""gate_stop.gate') IS NOT NULL
             ORDER BY t.id",
            [project],
""","""gate_stop.gate') IS NOT NULL
               AND (?2 <> 'vendor_tabs' OR json_extract(g.launch, '$.adapter.binding.gate_stop.gate') = 'vendor_limit')
             ORDER BY t.id",
            params![project, std::env::var("ARM").unwrap_or_default()],
""")
