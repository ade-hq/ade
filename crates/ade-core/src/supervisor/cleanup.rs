//! The folders of finished tasks, as the core looks after them by itself (core-ipc.md 4.4.9).

use std::sync::Mutex;

use super::Service;
use crate::{git, store::Store, wire::tasks::TaskSummary};

impl Service {
    /// The task is closed and its roles were put away, as far as that went. A pass writes the
    /// record of a folder that got none here.
    pub(crate) fn record_close(&self, store: &Mutex<Store>, task: &TaskSummary) {
        let Some(worktree) = &task.worktree_id else {
            return;
        };
        let written = self.with_git_context(store, |context| git::record_close(context, worktree));
        if written.is_err() {
            self.trace("worktree.close_record_failed");
        }
    }
}
