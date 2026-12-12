use super::*;
use crate::wire::tasks::TaskMergeReceipt;

impl Store {
    pub(crate) fn task_merge_receipt(
        &self,
        project: &str,
        receipt: &str,
    ) -> Result<Option<TaskMergeReceipt>, StoreError> {
        let Some(mut record): Option<TaskMergeReceipt> = read_one(
            &self.connection,
            "SELECT json_set(data, '$.state', state, '$.members', json('[]')) AS data
             FROM merge_receipts WHERE project_id = ?1 AND id = ?2",
            params![project, receipt],
            |row| from_json(row, "data"),
        )?
        else {
            return Ok(None);
        };
        record.members = read_many(
            &self.connection,
            "SELECT data FROM merge_members WHERE receipt_id = ?1 ORDER BY position",
            [receipt],
            |row| from_json(row, "data"),
        )?;
        Ok(Some(record))
    }

    pub(crate) fn task_merge(
        &self,
        task: &TaskRecord,
    ) -> Result<Option<TaskMergeReceipt>, StoreError> {
        let receipt: Option<String> = read_one(
            &self.connection,
            "SELECT r.id FROM merge_members m JOIN merge_receipts r ON r.id = m.receipt_id
             WHERE m.task_id = ?1 AND r.at >= ?2 AND r.state <> 'void'
             ORDER BY r.at DESC, r.id DESC LIMIT 1",
            params![task.summary.id, task.opened_at],
            |row| Ok(row.get(0)?),
        )?;
        receipt
            .map(|id| self.task_merge_receipt(&task.summary.project_id, &id))
            .transpose()
            .map(Option::flatten)
    }
}

pub(in crate::store) fn put(
    connection: &Connection,
    receipt: &TaskMergeReceipt,
    at: Millis,
) -> Result<(), StoreError> {
    let tasks = receipt
        .members
        .iter()
        .map(|member| &member.task_id)
        .collect::<Vec<_>>();
    connection.execute(
        "UPDATE merge_receipts SET state = 'void' WHERE state = 'approved' AND id <> ?1
         AND id IN (SELECT receipt_id FROM merge_members
                    WHERE state = 'approved' AND task_id IN (SELECT value FROM json_each(?2)))",
        params![receipt.id, to_json(&tasks)?],
    )?;
    connection.execute(
        "UPDATE merge_members SET state = 'void'
         WHERE state = 'approved' AND receipt_id IN (SELECT id FROM merge_receipts WHERE state = 'void')",
        [],
    )?;
    let state = enum_text(receipt.state)?;
    let mut header = receipt.clone();
    header.members.clear();
    connection.execute(
        "INSERT INTO merge_receipts (id, project_id, state, data, at)
         VALUES (?1, ?2, ?3, json_remove(?4, '$.members'), ?5)
         ON CONFLICT (id) DO UPDATE SET state = excluded.state, data = excluded.data",
        params![receipt.id, receipt.project_id, state, to_json(&header)?, at],
    )?;
    for (position, member) in receipt.members.iter().enumerate() {
        connection.execute(
            "INSERT INTO merge_members (receipt_id, position, task_id, state, data)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (receipt_id, position) DO UPDATE SET state = excluded.state, data = excluded.data",
            params![receipt.id, position as i64, member.task_id, state, to_json(member)?],
        )?;
    }
    Ok(())
}
