# Project Run

A project stores one binding. The project header shows its label as the Run action and the exact command in the tooltip. With no binding, the header shows a disabled Run action and explains that no agent has bound a command.

## Binding and consent

Negotiate `project_run` on the core connection. `project.run.show` returns the binding and the latest run independently. `project.run.set` accepts a label, a command and a checkout. The command goes to the host's shell as shell source. The working directory is the registered main checkout or a ready worktree of the project.

An agent may read and change the binding in its own project. The core records the binding agent and time and sends the owner a mail note with the label and command. Project Settings lets the owner set, edit or clear a binding. The confirmation dialog shows the command, working directory, shell, author and time, and links to Settings.

Only the owner, at the desktop or on a paired phone, can start or stop the run. The first start after an edit passes the binding revision and confirms the current working directory and shell. The core rechecks them at admission. Later starts reuse consent while the revision and launch terms match.

## Running and stopping

Each admitted start gets its own ordinary project terminal on the host. The desktop and phone attach to that terminal through the same stream. One active run is allowed per project. Replaying a start receipt returns its original result. Stop ends that run and keeps its output available. The header shows the latest status, result time, and exit code when there is one.

## Failure mail

A nonzero exit, a fatal signal or a startup failure records the command, working directory, exit code or startup error, and up to 4 KiB of plain diagnostic output. The core addresses the note to the binding agent if it is running. The fallback is the running project PM or the single agent. When no eligible role is running, the core keeps the failure for pickup at an eligible role's next start.

If the recipient already has a mail wait, the core can return the failure immediately. Otherwise it stays queued until the next mail wait or inbox read. The header distinguishes queued mail, an offline agent with a link to its start controls, and delivery with the recipient's name. Mail uses the existing delivery and acknowledgment rules in [Tasks](tasks.md). Delivery uses the mail transport throughout.
