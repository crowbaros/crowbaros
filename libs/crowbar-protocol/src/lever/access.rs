pub const CHOOSE_ACCESS: &str = "choose-access";
pub const CONFIGURED_ACCESS: &str = "configured";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WriteScope {
    ReadOnly,
    Workspace,
    Unrestricted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Review {
    Untrusted,
    OnRequest,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessMode {
    pub writes: WriteScope,
    pub review: Review,
    pub automatic: bool,
    pub network: bool,
    pub exclude_tmp: bool,
    pub exclude_tmpdir: bool,
}

impl AccessMode {
    pub fn parse(id: &str) -> Option<Self> {
        let mut words = id.split('+');
        let writes = match words.next()? {
            "read-only" => WriteScope::ReadOnly,
            "workspace-write" => WriteScope::Workspace,
            "unrestricted" => WriteScope::Unrestricted,
            _ => return None,
        };
        let all = writes == WriteScope::Unrestricted;
        let mut mode = Self {
            writes,
            review: if all { Review::Never } else { Review::OnRequest },
            automatic: false,
            network: all,
            exclude_tmp: false,
            exclude_tmpdir: false,
        };
        for word in words {
            match word {
                "untrusted" => mode.review = Review::Untrusted,
                "on-request" => mode.review = Review::OnRequest,
                "never" => mode.review = Review::Never,
                "automatic" => mode.automatic = true,
                "network" if writes == WriteScope::Workspace => mode.network = true,
                "no-tmp" if writes == WriteScope::Workspace => mode.exclude_tmp = true,
                "no-tmpdir" if writes == WriteScope::Workspace => mode.exclude_tmpdir = true,
                _ => return None,
            }
        }
        (mode.id() == id).then_some(mode)
    }

    pub fn id(self) -> String {
        let mut id = match self.writes {
            WriteScope::ReadOnly => "read-only",
            WriteScope::Workspace => "workspace-write",
            WriteScope::Unrestricted => "unrestricted",
        }
        .to_string();
        let all = self.writes == WriteScope::Unrestricted;
        match self.review {
            Review::Untrusted => id.push_str("+untrusted"),
            Review::OnRequest if all => id.push_str("+on-request"),
            Review::Never if !all => id.push_str("+never"),
            _ => {}
        }
        if self.automatic {
            id.push_str("+automatic");
        }
        if self.network && !all {
            id.push_str("+network");
        }
        if self.exclude_tmp {
            id.push_str("+no-tmp");
        }
        if self.exclude_tmpdir {
            id.push_str("+no-tmpdir");
        }
        id
    }

    pub fn label(self) -> &'static str {
        match self.writes {
            WriteScope::ReadOnly => "Read only",
            WriteScope::Workspace => "Workspace write",
            WriteScope::Unrestricted if self.review == Review::Never => "Full access",
            WriteScope::Unrestricted => "Unrestricted writes",
        }
    }

    pub fn display_name(self) -> String {
        let mut name = self.label().to_string();
        if self.writes == WriteScope::Workspace && self.network {
            name.push_str(" + network");
        }
        if self.exclude_tmp || self.exclude_tmpdir {
            name.push_str(" · limited temp files");
        }
        if self.review == Review::Never && self.writes != WriteScope::Unrestricted {
            name.push_str(" · no requests");
        } else if self.automatic {
            name.push_str(" · auto review");
        } else if self.review == Review::Untrusted {
            name.push_str(" · untrusted commands");
        }
        name
    }

    pub fn description(self) -> String {
        let mut text = match self.writes {
            WriteScope::ReadOnly => "Can run commands and read files. Writes are restricted".to_string(),
            WriteScope::Workspace => {
                let mut s = "Can run commands and write in the workspace".to_string();
                if !self.exclude_tmp {
                    s.push_str(" and /tmp");
                }
                if !self.exclude_tmpdir {
                    s.push_str(" and $TMPDIR");
                }
                s
            }
            WriteScope::Unrestricted => "Can run commands and write anywhere your account can".to_string(),
        };
        text.push_str(if self.network {
            ". Network enabled. "
        } else {
            ". Network restricted. "
        });
        text.push_str(match (self.review, self.automatic) {
            (Review::Never, _) => "No sandbox requests.",
            (_, true) => "Requests go to automatic review.",
            (Review::Untrusted, _) => "Asks for commands it does not trust.",
            (Review::OnRequest, _) => "Can ask you for more access.",
        });
        text
    }

    pub fn within(self, prior: Self) -> bool {
        let review_ok = self.review == prior.review
            || prior.writes == WriteScope::Unrestricted && prior.review == Review::Never
            || self.review == Review::Untrusted && prior.review == Review::OnRequest;
        self.writes <= prior.writes
            && (!self.network || prior.network)
            && (!self.automatic || prior.automatic)
            && (self.writes != WriteScope::Workspace
                || ((!prior.exclude_tmp || self.exclude_tmp) && (!prior.exclude_tmpdir || self.exclude_tmpdir)))
            && review_ok
    }
}

pub fn access_label(id: &str) -> Option<&'static str> {
    match id {
        CHOOSE_ACCESS => Some("Choose access"),
        CONFIGURED_ACCESS => Some("Harness settings"),
        _ => AccessMode::parse(id).map(AccessMode::label),
    }
}

pub fn mode_description(id: &str) -> String {
    match id {
        "ask-first" => "Asks before a command or an edit",
        "accept-edits" => "Accepts file edits, asks for commands",
        "auto" => "Decides what needs asking",
        "full-access" => "Asks nothing your account can do",
        "plan" => "Reads and plans, and changes nothing",
        _ => return AccessMode::parse(id).map_or_default(AccessMode::description),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_access_roundtrips_without_ambiguous_or_inapplicable_flags() {
        for id in [
            "unrestricted",
            "read-only",
            "workspace-write+untrusted+network+no-tmp",
            "workspace-write+never+no-tmpdir",
            "unrestricted+on-request+automatic",
        ] {
            let policy = AccessMode::parse(id).unwrap();
            assert_eq!(policy.id(), id);
            assert!(policy.description().contains("run commands"));
        }
        for id in [
            "read-only+network",
            "read-only+no-tmp",
            "unrestricted+never",
            "workspace-write+automatic+automatic",
            "workspace-write+extra",
        ] {
            assert_eq!(AccessMode::parse(id), None);
        }
    }

    #[test]
    fn names_distinguish_settings_from_simpler_choices() {
        let name = |id: &str| AccessMode::parse(id).unwrap().display_name();
        assert_ne!(name("read-only"), name("read-only+never"));
        assert_ne!(name("workspace-write"), name("workspace-write+network"));
        assert_ne!(name("workspace-write"), name("workspace-write+automatic"));
    }

    #[test]
    fn a_ceiling_includes_network_temporary_folders_and_request_review() {
        let policy = |id: &str| AccessMode::parse(id).unwrap();
        let workspace = policy("workspace-write");
        assert!(policy("read-only").within(workspace));
        assert!(workspace.within(policy("unrestricted")));
        assert!(!workspace.within(policy("workspace-write+no-tmp")));
        assert!(!workspace.within(policy("workspace-write+no-tmpdir")));
        assert!(!policy("workspace-write+network").within(workspace));
        assert!(!policy("read-only+automatic").within(workspace));
        assert!(!policy("read-only+never").within(workspace));
        assert!(policy("workspace-write+untrusted").within(workspace));
    }
}
