# The forced order: between the stored end of an agent and the word to the recovery one look begins.
p='crates/ade-core/src/pty/lifecycle.rs'; s=open(p).read()
a='        for task in service.warnings.ended(&row.id, process.generation) {\n'
assert s.count(a)==1,s.count(a)
s=s.replace(a,'''        #[cfg(test)]
        if std::env::var("ARM").is_ok_and(|arm| arm == "gap") {
            let (began, before) = (std::time::Instant::now(), service.recovery.passes_begun());
            while service.recovery.passes_begun() == before
                && began.elapsed() < std::time::Duration::from_secs(3)
            {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let looked = service.recovery.passes_begun() != before;
            // The look has taken its order by now and waits for the store, which this thread holds.
            std::thread::sleep(std::time::Duration::from_millis(50));
            eprintln!("FORCED ORDER: a look before the word to the recovery: {looked}, {} ms after the end", began.elapsed().as_millis());
        }
'''+a); open(p,'w').write(s)
