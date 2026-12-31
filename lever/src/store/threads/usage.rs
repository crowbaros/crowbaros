use super::Store;
use crowbar_protocol::lever::ActivityUsage;
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

fn failed(error: rusqlite::Error) -> String {
    format!("Could not read or save reported usage. {error}")
}

impl Store {
    pub(crate) fn record_usage(&self, thread: &str, session: &str, mut report: ActivityUsage) -> Result<(), String> {
        let prior = self
            .conn
            .prepare_cached(
                "SELECT m.value FROM threads t LEFT JOIN meta m ON m.key='activity_usage:'||t.id
             WHERE t.id=?1 AND t.harness_session_id=?2",
            )
            .and_then(|mut q| {
                q.query_row(params![thread, session], |r| r.get::<_, Option<String>>(0))
                    .optional()
            })
            .map_err(failed)?;
        let Some(prior) = prior else { return Ok(()) };
        if let Some(last) = prior
            .as_deref()
            .and_then(|raw| serde_json::from_str::<ActivityUsage>(raw).ok())
        {
            if report.session_cost.is_some() {
                report.tokens = report.tokens.or(last.tokens);
            } else {
                report.session_cost.clone_from(&last.session_cost);
            }
            if report == last {
                return Ok(());
            }
        }
        let encoded = serde_json::to_string(&report).map_err(|error| error.to_string())?;
        self.conn
            .prepare_cached(
                "INSERT INTO meta(key,value) VALUES('activity_usage:'||?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            )
            .and_then(|mut q| q.execute(params![thread, encoded]))
            .map(drop)
            .map_err(failed)
    }

    pub(crate) fn activity_usage(&self) -> Result<HashMap<String, ActivityUsage>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT t.id,m.value FROM threads t JOIN meta m ON m.key='activity_usage:'||t.id
             WHERE t.archived=0 AND t.harness_session_id IS NOT NULL",
            )
            .map_err(failed)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(failed)?;
        let mut reports = HashMap::new();
        for row in rows {
            let (thread, raw) = row.map_err(failed)?;
            if let Ok(report) = serde_json::from_str(&raw) {
                reports.insert(thread, report);
            }
        }
        Ok(reports)
    }
}
