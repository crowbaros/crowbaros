// SPDX-License-Identifier: MIT

fn is_service_account(name: &str) -> bool {
    name.is_empty() || name == "root" || name == "nobody" || name.starts_with("crowbar-")
}

fn gecos_display_name(gecos: &str) -> Option<String> {
    let first = gecos.split(',').next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

fn person_label_from(env_user: Option<&str>, passwd: Option<&str>) -> String {
    let entries: Vec<(&str, u32, &str)> = passwd
        .unwrap_or("")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let _pw = fields.next()?;
            let uid = fields.next()?.parse::<u32>().ok()?;
            let _gid = fields.next()?;
            let gecos = fields.next().unwrap_or("");
            Some((name, uid, gecos))
        })
        .collect();
    if let Some(user) = env_user.map(str::trim).filter(|u| !is_service_account(u)) {
        if let Some((_, _, gecos)) = entries.iter().find(|(n, _, _)| *n == user)
            && let Some(display) = gecos_display_name(gecos)
        {
            return display;
        }
        return user.to_string();
    }
    if let Some((name, _, gecos)) = entries
        .iter()
        .find(|(n, uid, _)| *uid >= 1000 && *uid < 65534 && !is_service_account(n))
    {
        return gecos_display_name(gecos).unwrap_or_else(|| (*name).to_string());
    }
    "Person".into()
}

/// What the lock screen calls the person: their full name, or the name of their account. Any account
/// may ask, the shell's own too.
pub fn person_label() -> String {
    let env_user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).ok();
    let passwd = std::fs::read_to_string("/etc/passwd").ok();
    person_label_from(env_user.as_deref(), passwd.as_deref())
}

#[cfg(test)]
mod tests {
    use super::person_label_from;

    #[test]
    fn the_persons_programs_and_the_shell_call_them_by_the_same_name() {
        let services = concat!(
            "root:x:0:0:root:/root:/bin/sh\n",
            "crowbar-compositor:x:1000:1000::/home/crowbar-compositor:/bin/sh\n",
            "crowbar-shell:x:1001:1001::/home/crowbar-shell:/bin/sh\n",
        );
        assert_eq!(person_label_from(Some("crowbar-shell"), Some(services)), "Person");
        assert_eq!(person_label_from(None, None), "Person");
        for (about, name) in [("", "alex"), (",,,", "alex"), ("Alex Reed,Studio 4,,", "Alex Reed")] {
            let accounts = format!("{services}alex:x:1003:1003:{about}:/home/alex:/bin/bash\n");
            for asks in [Some("crowbar-shell"), Some("alex"), None] {
                assert_eq!(person_label_from(asks, Some(&accounts)), name, "{asks:?}");
            }
        }
    }
}
