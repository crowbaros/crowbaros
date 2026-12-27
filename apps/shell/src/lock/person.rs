// SPDX-License-Identifier: MIT
//! What the lock screen calls the person.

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

pub(crate) fn person_label() -> String {
    let env_user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).ok();
    let passwd = std::fs::read_to_string("/etc/passwd").ok();
    person_label_from(env_user.as_deref(), passwd.as_deref())
}

#[cfg(test)]
mod tests {
    use super::person_label_from;

    #[test]
    fn person_label_prefers_the_human_account_then_the_fallback() {
        let passwd = concat!(
            "root:x:0:0:root:/root:/bin/sh\n",
            "crowbar-compositor:x:1000:1000::/home/crowbar-compositor:/bin/sh\n",
            "crowbar-shell:x:1001:1001::/home/crowbar-shell:/bin/sh\n",
        );
        assert_eq!(person_label_from(Some("crowbar-shell"), Some(passwd)), "Person");
        let with_lab = format!("{passwd}crowbar:x:1003:1003::/home/crowbar:/bin/bash\n");
        assert_eq!(person_label_from(Some("crowbar-shell"), Some(&with_lab)), "crowbar");
        let with_human = format!("{passwd}jason:x:1003:1003:Jason Alexander,,,:/home/jason:/bin/bash\n");
        assert_eq!(
            person_label_from(Some("crowbar-shell"), Some(&with_human)),
            "Jason Alexander"
        );
        assert_eq!(person_label_from(Some("jason"), Some(&with_human)), "Jason Alexander");
    }
}
