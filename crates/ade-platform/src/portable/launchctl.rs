//! What `launchctl print` says about the LaunchAgent's job (contract 3.3). Apple calls that report
//! diagnostic output, so it serves only the status and the refusal to unregister a job whose state
//! is not understood.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Runs(u32),
    HasNoProcess,
}

/// The job as the report has it, or `None` when it says neither. launchd holds a job back for some
/// seconds after it ended, and while its program cannot be started: `spawn scheduled`.
pub fn job(report: &str) -> Option<Job> {
    if let Some(pid) = report
        .lines()
        .find_map(|line| line.strip_prefix("\tpid = "))
    {
        return pid
            .parse::<u32>()
            .ok()
            .filter(|pid| *pid != 0)
            .map(Job::Runs);
    }
    report
        .lines()
        .any(|line| line == "\tstate = not running" || line == "\tstate = spawn scheduled")
        .then_some(Job::HasNoProcess)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(state: &str) -> String {
        format!(
            "gui/501/io.github.dxvsi.ade.core = {{\n\tactive count = 0\n\t{state}\n\n\
             \tprogram identifier = Contents/MacOS/ade-core (mode: 2)\n\
             \tendpoints = {{\n\t\tstate = active\n\t}}\n\
             \truns = 1\n\tlast exit code = 3\n}}\n"
        )
    }

    #[test]
    fn a_job_that_runs_has_its_pid() {
        let running = report("state = running\n\tpid = 13772");
        assert_eq!(job(&running), Some(Job::Runs(13772)));
    }

    #[test]
    fn a_job_that_does_not_run_or_waits_has_no_process() {
        assert_eq!(job(&report("state = not running")), Some(Job::HasNoProcess));
        assert_eq!(
            job(&report("state = spawn scheduled")),
            Some(Job::HasNoProcess)
        );
    }

    #[test]
    fn a_report_that_says_neither_is_not_understood() {
        for state in ["state = running", "state = exited", "pid = 0", "pid = ?"] {
            assert_eq!(job(&report(state)), None, "{state}");
        }
        assert_eq!(job(""), None);
    }
}
