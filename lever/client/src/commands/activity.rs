use super::{ClientRequest, Connection, Ended, Reply, Result, plain, refused};
use crowbar_protocol::lever::{ActivityAction, ActivityReport, STOP_ACTIVITY_EFFECTS, activity_summary};
use std::io::Write;

fn line(text: &str) -> String {
    plain(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn activity(lever: &mut Connection, query: &ActivityAction) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::InspectActivity {
        request: 1,
        query: query.clone(),
    })?;
    let Reply::ActivityReport { request: 1, report } = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    show(&mut std::io::stdout().lock(), &report)
}

fn show(out: &mut impl Write, report: &ActivityReport) -> Result<Ended> {
    match report {
        ActivityReport::Machine { threads, projects } => {
            if threads.is_empty() && projects.is_empty() {
                writeln!(out, "No threads yet. Send a message to start one.")?;
                return Ok(Ended::Done);
            }
            writeln!(out, "Activity · {}", activity_summary(threads))?;
            for project in projects {
                let title = project.name.as_deref().unwrap_or(&project.project);
                writeln!(out, "\n{} · {}", line(title), line(&project.project))?;
                writeln!(out, "  {}\n  {}", project.cpu(), project.memory())?;
                for setup in &project.setups {
                    writeln!(out, "  {}", line(&setup.description()))?;
                    for process in &setup.processes {
                        writeln!(out, "    {} · {}", line(&process.description()), process.resources())?;
                    }
                }
                for process in &project.actions {
                    writeln!(out, "  {} · {}", line(&process.description()), process.resources())?;
                }
            }
            for row in threads {
                let id = line(&row.thread);
                write!(out, "\n{} · {}", row.status(), line(row.project_label()))?;
                if let Some(project) = &row.project {
                    write!(out, " · {}", line(project))?;
                }
                writeln!(out, " · {} · {id}", line(&row.title))?;
                if let Some(parent) = &row.parent {
                    writeln!(out, "  Attached to {}", line(parent))?;
                }
                if row.attached_work {
                    writeln!(out, "  Attached work is still active")?;
                }
                if !row.requests.is_empty() {
                    writeln!(
                        out,
                        "  Requests waiting · {} · crowbar-agent decisions",
                        row.requests.len()
                    )?;
                }
                if row.assignments > 0 || row.waits > 0 || row.queued {
                    writeln!(
                        out,
                        "  Waiting assignments {} · Waits {}{}",
                        row.assignments,
                        row.waits,
                        if row.queued { " · Message queued" } else { "" }
                    )?;
                }
                for pending in &row.pending {
                    writeln!(out, "  {}", pending.description())?;
                }
                for task in &row.paired {
                    writeln!(out, "  {}", line(&task.description()))?;
                }
                if row.paired.iter().any(|task| task.stopping) {
                    writeln!(out, "  {}", crowbar_protocol::lever::paired_stop_notice(&id))?;
                }
                for waiting in &row.waiting_deadlines {
                    writeln!(out, "  {}", line(&waiting.description()))?;
                }
                if let Some(time) = &row.timing {
                    writeln!(out, "  {}", line(&time.description()))?;
                    if time.deadline.is_some() && !time.ended {
                        writeln!(out, "  {}", crowbar_protocol::lever::DELIVERY_DEADLINE)?;
                    }
                }
                if let Some(resume) = row.resumption() {
                    writeln!(out, "  {resume}")?;
                }
                writeln!(out, "  {}", line(&row.usage.description()))?;
                for helper in &row.helpers {
                    writeln!(
                        out,
                        "  Subagent {} · {} · Turn {}",
                        line(&helper.id),
                        line(&helper.title),
                        helper.turn
                    )?;
                }
                for action in &row.actions {
                    writeln!(out, "  Project action · {}", line(&action.description()))?;
                }
                for process in &row.processes {
                    writeln!(out, "  {} · {}", line(&process.in_thread(row)), process.resources())?;
                }
                writeln!(out, "  crowbar-agent --resume {id}")?;
                if row.can_stop() {
                    writeln!(out, "  Preview Stop · crowbar-agent activity --stop {id}")?;
                }
            }
        }
        ActivityReport::Preview { preview, targets } => {
            let Some(first) = targets.first() else {
                writeln!(out, "No work to stop.")?;
                return Ok(Ended::Failed);
            };
            writeln!(out, "Stop scope")?;
            for target in targets {
                writeln!(
                    out,
                    "  {} · {} · {}",
                    line(&target.title),
                    line(&target.thread),
                    line(&target.effects())
                )?;
            }
            writeln!(out, "{STOP_ACTIVITY_EFFECTS}")?;
            writeln!(
                out,
                "To stop this work, run crowbar-agent activity --stop {} --confirm {}",
                line(&first.thread),
                line(preview)
            )?;
        }
        ActivityReport::Stopped { thread } => writeln!(out, "Asked {} and its attached work to stop.", line(thread))?,
        ActivityReport::Unavailable { reason } => {
            writeln!(out, "{}", line(reason))?;
            return Ok(Ended::Failed);
        }
    }
    Ok(Ended::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn machine_activity_routes_to_an_owner_and_only_a_preview_prints_confirmation() {
        let report = serde_json::from_value(json!({
            "view":"machine", "threads":[{
                "thread":"t-1","title":"Review\nwork","project":"p-one","project_name":"Book",
                "outcome":"working","working":true,"waiting":false,"queued":false,"assignments":0,
                "requests":[],"waits":0,"helpers":[{"id":"h1","turn":2,"title":"Read"}],
                "pending":[{"kind":"assignment"},{"kind":"side"}],
                "paired":[{"task":"task-1","machine":{"id":"desk-id","name":"Desk"},"contacted":true,"stopping":true}],
                "actions":[{"run":"a-2","name":"Check\nbook"},{"run":"action-3","name":"Apply changes","pending":true}],
                "processes":[{"pid":71,"name":"server","role":"mcp-server"},{"pid":72,"role":"command","turn":2,"helper":"h1","cpu_ms":3}]
            }]
        })).unwrap();
        let mut output = Vec::new();
        assert_eq!(show(&mut output, &report).unwrap(), Ended::Done);
        let text = String::from_utf8(output).unwrap();
        for expected in [
            "1 working",
            "Book · p-one · Review work · t-1",
            "Checking folders for an assignment",
            "Checking folders for Side",
            "Stop requested task-1 · Desk · desk-id",
            "crowbar-agent tasks t-1",
            "Project action · Check book (a-2)",
            "Project action · Apply changes (pending action-3)",
            "MCP server · PID 71",
            "CPU time unknown",
            "Command · PID 72 · Turn 2 · Subagent h1",
            "Resident memory unknown",
            "crowbar-agent --resume t-1",
            "crowbar-agent activity --stop t-1",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("--confirm"));
        let preview = serde_json::from_value(json!({
            "view":"preview","preview":"check","targets":[{"thread":"t-1","title":"Review work","turn":2,"helpers":1,
            "requests":1,"queued":2,"assignments":0,"waits":0,
            "outgoing":[{"thread":"t-2","message":"q-1"},{"thread":"t-3","turn":5}],
            "paired":[{"task":"task-1","machine":{"id":"first-id","name":"Desk"},"contacted":true},
                      {"task":"task-2","machine":{"id":"other-id","name":"Desk"},"contacted":false}],
            "actions":[{"run":"a-2","name":"Check\nbook"},{"run":"action-3","name":"Apply changes","pending":true}],
            "setups":[{"thread":"t-4","project":"p-1","run":"a-1","caller":"t-1"}]},
            {"thread":"t-5","title":"Review maps","helpers":0,"requests":0,"queued":0,
             "assignments":0,"waits":0,"session_processes":true,"pending":[{"kind":"message"},{"kind":"compaction","turn":3}]}]
        }))
        .unwrap();
        let mut output = Vec::new();
        assert_eq!(show(&mut output, &preview).unwrap(), Ended::Done);
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Turn 2 · 1 subagent · 1 request · 2 queued messages"));
        assert!(text.contains("Withdraw queued message q-1 from t-2"));
        assert!(text.contains("Stop turn 5 in t-3 before the message is sent"));
        assert!(
            text.contains("Request Stop for task-1 on Desk · first-id. Work may continue until that machine confirms.")
        );
        assert!(text.contains("Cancel unsent assignment task-2 for Desk · other-id"));
        assert!(text.contains("Cancel project action Check book (a-2)"));
        assert!(text.contains("Cancel project action Apply changes (pending action-3)"));
        assert!(text.contains("Cancel copy setup a-1 for t-4 in p-1 and keep the copy"));
        assert!(text.contains("Review maps · t-5 · End processes in this session"));
        assert!(text.contains("Cancel unsent message"));
        assert!(text.contains("Cancel background compaction after turn 3"));
        assert!(text.contains(STOP_ACTIVITY_EFFECTS));
        assert!(text.contains("crowbar-agent activity --stop t-1 --confirm check"));
    }
}
