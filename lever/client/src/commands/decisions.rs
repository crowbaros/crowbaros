use super::{ClientRequest, Connection, Ended, Reply, Result, plain, refused};
use crowbar_protocol::lever::{DECISION_VERSION, Decision, DecisionTarget};
use std::io::Write;

fn line(value: &str) -> String {
    plain(value).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn show(out: &mut impl Write, decisions: &[Decision]) -> Result<()> {
    if decisions.is_empty() {
        return writeln!(out, "No decisions waiting.");
    }
    let count = decisions.len();
    writeln!(out, "{count} {}", if count == 1 { "decision" } else { "decisions" })?;
    let mut previous = None;
    for item in decisions {
        let group = (&item.project, &item.goal);
        if previous != Some(group) {
            write!(out, "\n{}", line(item.project_label()))?;
            if let Some(id) = &item.project {
                write!(out, " · {}", line(id))?;
            }
            if let Some(goal) = &item.goal {
                write!(out, " · Goal {} · Revision {}", line(&goal.goal), goal.revision)?;
                if !goal.text.is_empty() {
                    write!(out, " · {}", line(&goal.text))?;
                }
            }
            writeln!(out)?;
            previous = Some(group);
        }
        let link = &item.link;
        let thread = line(&link.thread);
        let (kind, id) = link.target.identity();
        writeln!(out, "  {} · {}", link.target.status(), item.reason.label())?;
        write!(
            out,
            "    {} {thread} · Turn {} · {kind} {}",
            item.origin.label(),
            link.turn,
            line(id)
        )?;
        let route = match &link.target {
            DecisionTarget::Share { .. } => "Open the Agent drawer and press Ctrl+Shift+L to review this share.".into(),
            DecisionTarget::DesktopAsk { .. } => "Review the ask on the desktop.".into(),
            DecisionTarget::Request { .. } => format!("crowbar-agent --resume {thread}"),
            DecisionTarget::Start { group, .. } => {
                write!(out, " · Group {}", line(group))?;
                format!("crowbar-agent tasks {thread}")
            }
            DecisionTarget::Recovery { revision, .. } | DecisionTarget::Review { revision, .. } => {
                write!(out, " · Revision {revision}")?;
                format!("crowbar-agent tasks {thread}")
            }
        };
        writeln!(out, "\n    {}\n    {route}", item.consequence())?;
    }
    Ok(())
}

pub(crate) fn decisions(lever: &mut Connection) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Decisions {
        version: DECISION_VERSION,
    })?;
    let Reply::Decisions {
        version: DECISION_VERSION,
        decisions,
    } = reply
    else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    show(&mut std::io::stdout().lock(), &decisions)?;
    Ok(Ended::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_heading_per_goal_and_a_separate_route_for_each_decision() {
        let row = |reason, target, goal| {
            serde_json::from_value::<Decision>(json!({
                "project":"book", "project_name":"Book\r\n\tnotes",
                "goal":{"thread":"owner","goal":goal,"revision":2,"text":"Check\n\u{1b}titles"},
                "origin":"delegate", "reason":reason, "link":{"thread":"helper","turn":3,"target":target}
            }))
            .unwrap()
        };
        let rows = [
            row("command", json!({"kind":"request","id":"a"}), "one"),
            row("clipboard", json!({"kind":"share","id":"b"}), "one"),
            row("desktop-ask", json!({"kind":"desktop-ask","id":"c"}), "two"),
            row(
                "result-on-hold",
                json!({"kind":"review","group":"d","revision":4}),
                "two",
            ),
        ];
        let mut out = Vec::new();
        show(&mut out, &rows).unwrap();
        let shown = String::from_utf8(out).unwrap();
        assert!(shown.starts_with("4 decisions\n"));
        assert_eq!(shown.matches("Book notes · book · Goal").count(), 2);
        assert_eq!(shown.matches("Revision 2 · Check ␛titles").count(), 2);
        assert!(!shown.contains(['\r', '\t', '\u{1b}']));
        assert_eq!(shown.matches("Delegate helper · Turn 3").count(), 4);
        for route in [
            "crowbar-agent --resume helper",
            "Ctrl+Shift+L",
            "on the desktop",
            "crowbar-agent tasks helper",
        ] {
            assert_eq!(shown.matches(route).count(), 1, "{shown}");
        }
        assert!(shown.contains("Ready for review") && shown.contains("review d · Revision 4"));
        assert!(!shown.contains("--answer"));
    }
}
