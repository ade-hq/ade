-- Cleaning up task folders (core-ipc.md 4.4.9 and 6.7).
-- When the person pinned the folder. NULL: not pinned.
ALTER TABLE worktrees ADD COLUMN pinned_at INTEGER;
-- JSON, what a pass knew of the folder's finished work. NULL until a pass wrote it.
ALTER TABLE worktrees ADD COLUMN finished TEXT;
-- JSON, the project's last pass. NULL before its first.
ALTER TABLE projects ADD COLUMN cleanup_pass TEXT;
