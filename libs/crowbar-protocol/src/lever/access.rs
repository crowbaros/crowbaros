pub const MODEL_WITHOUT_AUTO: &str = "Choose access. This Model doesn’t support Auto.";
pub const HARNESS_WITHOUT_AUTO: &str = "Choose access. This harness doesn’t offer Auto here.";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessSource {
    User,
    Project,
    Profile,
    Managed,
    ManagedAndFile,
    UserAndProject,
    UserAndProfile,
    ProfileAndProject,
    UserProfileAndProject,
}

impl AccessSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "config.toml",
            Self::Project => "Project config.toml",
            Self::Profile => "Codex profile",
            Self::Managed => "Managed settings",
            Self::ManagedAndFile => "Managed settings and config.toml",
            Self::UserAndProject => "User and project config.toml",
            Self::UserAndProfile => "config.toml and Codex profile",
            Self::ProfileAndProject => "Codex profile and project config.toml",
            Self::UserProfileAndProject => "User and project config.toml and Codex profile",
        }
    }

    pub fn in_sentence(self) -> &'static str {
        match self {
            Self::Project => "the project’s config.toml",
            Self::Profile => "a Codex profile",
            Self::Managed => "managed settings",
            Self::ManagedAndFile => "managed settings and config.toml",
            Self::UserAndProject => "your config.toml and the project’s",
            Self::UserProfileAndProject => "your config.toml, the project’s and a Codex profile",
            Self::UserAndProfile => "your config.toml and a Codex profile",
            Self::ProfileAndProject => "a Codex profile and the project’s config.toml",
            Self::User => self.label(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessChoice {
    Auto,
    AskFirst,
    FullAccess,
}

impl AccessChoice {
    pub fn mode(self) -> AccessMode {
        match self {
            Self::Auto => AccessMode::AUTO,
            Self::AskFirst => AccessMode {
                writes: WriteScope::ReadOnly,
                automatic: false,
                ..AccessMode::AUTO
            },
            Self::FullAccess => AccessMode {
                writes: WriteScope::Unrestricted,
                review: Review::Never,
                automatic: false,
                network: true,
                ..AccessMode::AUTO
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessChange {
    pub choice: AccessChoice,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InstanceAccess {
    pub mode: String,
    pub source: Option<AccessSource>,
    pub version: Option<String>,
    pub conflict: bool,
    pub auto_notice: Option<String>,
    pub complete: bool,
}

pub fn is_auto_mode(mode: &str) -> bool {
    mode == "auto" || AccessMode::parse(mode) == Some(AccessMode::AUTO)
}

impl AccessMode {
    pub const AUTO_ID: &str = "workspace-write+automatic";

    pub const AUTO: Self = Self {
        writes: WriteScope::Workspace,
        review: Review::OnRequest,
        automatic: true,
        network: false,
        exclude_tmp: false,
        exclude_tmpdir: false,
    };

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
        if self == Self::AUTO {
            return "Auto";
        }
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
        } else if self.automatic && self != Self::AUTO {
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
            (_, true) => "Codex reviews requests for more access.",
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

    /// The access left for this mode under `ceiling`. The result is always
    /// within `ceiling`. A mode already within it stays as it is. Where the two
    /// ask in ways that can't be compared, the ceiling's way applies.
    pub fn limited_to(self, ceiling: Self) -> Self {
        if self.within(ceiling) {
            return self;
        }
        let writes = self.writes.min(ceiling.writes);
        let workspace = writes == WriteScope::Workspace;
        let keeps_review = ceiling.writes == WriteScope::Unrestricted && ceiling.review == Review::Never
            || self.review == Review::Untrusted && ceiling.review == Review::OnRequest;
        Self {
            writes,
            review: if keeps_review { self.review } else { ceiling.review },
            automatic: self.automatic && ceiling.automatic,
            network: self.network && ceiling.network && writes != WriteScope::ReadOnly,
            exclude_tmp: workspace && (self.exclude_tmp || ceiling.exclude_tmp),
            exclude_tmpdir: workspace && (self.exclude_tmpdir || ceiling.exclude_tmpdir),
        }
    }

    /// The access left while the harness only plans in this mode. It asks for
    /// no more than the mode itself.
    pub fn while_planning(self) -> Self {
        Self {
            writes: WriteScope::ReadOnly,
            network: false,
            exclude_tmp: false,
            exclude_tmpdir: false,
            ..self
        }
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
        "ask-first" => "Asks before commands and edits unless already allowed.",
        "accept-edits" => "Can edit files without asking. May ask to run commands.",
        "auto" => "Decides which actions need your approval.",
        "full-access" => "Can run commands and edit files without asking.",
        "plan" => "Plans the work. This mode alone cannot prevent edits.",
        _ => return AccessMode::parse(id).map_or_default(AccessMode::description),
    }
    .to_string()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn all_representable_modes() -> Vec<AccessMode> {
        let mut modes = Vec::with_capacity(144);
        for writes in [WriteScope::ReadOnly, WriteScope::Workspace, WriteScope::Unrestricted] {
            for review in [Review::Untrusted, Review::OnRequest, Review::Never] {
                for automatic in [false, true] {
                    for network in [false, true] {
                        for exclude_tmp in [false, true] {
                            for exclude_tmpdir in [false, true] {
                                modes.push(AccessMode {
                                    writes,
                                    review,
                                    automatic,
                                    network,
                                    exclude_tmp,
                                    exclude_tmpdir,
                                });
                            }
                        }
                    }
                }
            }
        }
        modes
    }

    fn is_canonical(mode: AccessMode) -> bool {
        match mode.writes {
            WriteScope::ReadOnly => !mode.network && !mode.exclude_tmp && !mode.exclude_tmpdir,
            WriteScope::Workspace => true,
            WriteScope::Unrestricted => mode.network && !mode.exclude_tmp && !mode.exclude_tmpdir,
        }
    }

    pub(in super::super) fn canonical_modes() -> Vec<(AccessMode, String)> {
        all_representable_modes()
            .into_iter()
            .filter(|mode| is_canonical(*mode))
            .map(|mode| (mode, mode.id()))
            .collect()
    }

    #[test]
    fn harness_modes_explain_when_actions_can_run_without_a_prompt() {
        assert_eq!(
            mode_description("ask-first"),
            "Asks before commands and edits unless already allowed."
        );
        assert_eq!(
            mode_description("accept-edits"),
            "Can edit files without asking. May ask to run commands."
        );
        assert_eq!(mode_description("auto"), "Decides which actions need your approval.");
        assert_eq!(
            mode_description("plan"),
            "Plans the work. This mode alone cannot prevent edits."
        );
        assert_eq!(
            mode_description("full-access"),
            "Can run commands and edit files without asking."
        );
        for (access, id) in canonical_modes() {
            assert_eq!(mode_description(&id), access.description(), "{id}");
        }
        assert!(mode_description("unknown").is_empty());
    }

    #[test]
    fn every_canonical_mode_roundtrips_uniquely_and_malformed_ids_are_rejected() {
        let mut canonical = Vec::new();
        let mut normalized_unrestricted = 0;
        for mode in all_representable_modes() {
            let id = mode.id();
            if is_canonical(mode) {
                assert_eq!(AccessMode::parse(&id), Some(mode), "{id}");
                assert_eq!(access_label(&id), Some(mode.label()), "{id}");
                assert!(mode.description().contains("run commands"), "{id}");
                canonical.push((mode, id));
            } else if mode.writes == WriteScope::Unrestricted
                && !mode.network
                && !mode.exclude_tmp
                && !mode.exclude_tmpdir
            {
                assert_eq!(
                    AccessMode::parse(&id),
                    Some(AccessMode { network: true, ..mode }),
                    "{id}"
                );
                normalized_unrestricted += 1;
            } else {
                assert_eq!(AccessMode::parse(&id), None, "{id}");
            }
        }
        assert_eq!(canonical.len(), 60);
        assert_eq!(normalized_unrestricted, 6);
        for (i, (a, id_a)) in canonical.iter().enumerate() {
            for (b, id_b) in &canonical[i + 1..] {
                assert_ne!(id_a, id_b, "{a:?} and {b:?} collided on {id_a}");
            }
        }
        for (id, expected) in [
            (
                "workspace-write+untrusted+automatic+network+no-tmp+no-tmpdir",
                AccessMode {
                    writes: WriteScope::Workspace,
                    review: Review::Untrusted,
                    automatic: true,
                    network: true,
                    exclude_tmp: true,
                    exclude_tmpdir: true,
                },
            ),
            (
                "workspace-write+never+no-tmpdir",
                AccessMode {
                    writes: WriteScope::Workspace,
                    review: Review::Never,
                    automatic: false,
                    network: false,
                    exclude_tmp: false,
                    exclude_tmpdir: true,
                },
            ),
            (
                "unrestricted+on-request+automatic",
                AccessMode {
                    writes: WriteScope::Unrestricted,
                    review: Review::OnRequest,
                    automatic: true,
                    network: true,
                    exclude_tmp: false,
                    exclude_tmpdir: false,
                },
            ),
        ] {
            assert_eq!(AccessMode::parse(id), Some(expected), "{id}");
            assert_eq!(expected.id(), id);
        }
        for id in [
            "read-only+network",
            "read-only+no-tmp",
            "unrestricted+never",
            "workspace-write+automatic+automatic",
            "workspace-write+extra",
            "workspace-write+no-tmpdir+no-tmp",
            "workspace-write+network+untrusted",
        ] {
            assert_eq!(AccessMode::parse(id), None, "{id}");
        }
    }

    #[test]
    fn only_the_standard_reviewed_workspace_is_auto() {
        for (mode, id) in canonical_modes() {
            let auto = id == "workspace-write+automatic";
            assert_eq!(super::is_auto_mode(&id), auto, "{id}");
            assert_eq!(mode.label() == "Auto", auto, "{id}");
            assert_eq!(mode.display_name() == "Auto", auto, "{id}");
        }
        assert_eq!(
            AccessMode::AUTO.description(),
            "Can run commands and write in the workspace and /tmp and $TMPDIR. Network restricted. Codex reviews requests for more access."
        );
    }

    #[test]
    fn names_distinguish_settings_from_simpler_choices() {
        let name = |id: &str| AccessMode::parse(id).unwrap().display_name();
        assert_ne!(name("read-only"), name("read-only+never"));
        assert_ne!(name("workspace-write"), name("workspace-write+network"));
        assert_ne!(name("workspace-write"), name("workspace-write+automatic"));
    }

    #[test]
    fn ceiling_examples_show_tightening_and_refused_escalation() {
        let policy = |id: &str| AccessMode::parse(id).unwrap();
        let workspace = policy("workspace-write");
        assert!(policy("read-only").within(workspace));
        assert!(workspace.within(policy("unrestricted")));
        assert!(policy("workspace-write+untrusted").within(workspace));
        assert!(!workspace.within(policy("workspace-write+no-tmp")));
        assert!(!policy("workspace-write+network").within(workspace));
        assert!(!policy("read-only+automatic").within(workspace));
        assert!(!policy("read-only+never").within(workspace));
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    impl kani::Arbitrary for WriteScope {
        fn any() -> Self {
            let value = match kani::any::<u8>() {
                0 => Self::ReadOnly,
                1 => Self::Workspace,
                _ => Self::Unrestricted,
            };
            match value {
                Self::ReadOnly | Self::Workspace | Self::Unrestricted => value,
            }
        }
    }

    impl kani::Arbitrary for Review {
        fn any() -> Self {
            let value = match kani::any::<u8>() {
                0 => Self::Untrusted,
                1 => Self::OnRequest,
                _ => Self::Never,
            };
            match value {
                Self::Untrusted | Self::OnRequest | Self::Never => value,
            }
        }
    }

    impl kani::Arbitrary for AccessMode {
        fn any() -> Self {
            Self {
                writes: kani::any(),
                review: kani::any(),
                automatic: kani::any(),
                network: kani::any(),
                exclude_tmp: kani::any(),
                exclude_tmpdir: kani::any(),
            }
        }
    }

    fn any_canonical_mode() -> AccessMode {
        let writes: WriteScope = kani::any();
        let review: Review = kani::any();
        let automatic: bool = kani::any();
        match writes {
            WriteScope::ReadOnly => AccessMode {
                writes,
                review,
                automatic,
                network: false,
                exclude_tmp: false,
                exclude_tmpdir: false,
            },
            WriteScope::Workspace => AccessMode {
                writes,
                review,
                automatic,
                network: kani::any(),
                exclude_tmp: kani::any(),
                exclude_tmpdir: kani::any(),
            },
            WriteScope::Unrestricted => AccessMode {
                writes,
                review,
                automatic,
                network: true,
                exclude_tmp: false,
                exclude_tmpdir: false,
            },
        }
    }

    /// Contract: `AccessMode::within` is a partial order (reflexive, antisymmetric,
    /// and transitive) over all canonical `AccessMode` values, and reflexive over
    /// all representable `AccessMode` structs.
    /// Domain: All 60 canonical modes (60^3 triples) and all 144 raw structs.
    /// Assumptions / bounds: None; full domain constructed directly.
    #[kani::proof]
    fn within_is_a_partial_order_on_canonical_modes() {
        let a = any_canonical_mode();
        let b = any_canonical_mode();
        let c = any_canonical_mode();

        assert!(a.within(a));
        if a.within(b) && b.within(a) {
            assert_eq!(a, b);
        }
        if a.within(b) && b.within(c) {
            assert!(a.within(c));
        }

        let raw: AccessMode = kani::any();
        assert!(raw.within(raw));
    }

    /// Contract: Whenever `next.within(prior)` holds, `next` never escalates write
    /// scope, network access, automatic review, or workspace temp-folder access
    /// beyond `prior`.
    /// Domain: All 144^2 = 20,736 representable `AccessMode` pairs.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn within_forbids_write_network_temp_and_automatic_escalation() {
        let next: AccessMode = kani::any();
        let prior: AccessMode = kani::any();

        if next.within(prior) {
            match prior.writes {
                WriteScope::ReadOnly => assert_eq!(next.writes, WriteScope::ReadOnly),
                WriteScope::Workspace => assert_ne!(next.writes, WriteScope::Unrestricted),
                WriteScope::Unrestricted => {}
            }
            if !prior.network {
                assert!(!next.network);
            }
            if !prior.automatic {
                assert!(!next.automatic);
            }
            if next.writes == WriteScope::Workspace && prior.writes == WriteScope::Workspace {
                if prior.exclude_tmp {
                    assert!(next.exclude_tmp);
                }
                if prior.exclude_tmpdir {
                    assert!(next.exclude_tmpdir);
                }
            }
        }
    }

    /// Contract: Whenever `next.within(prior)` holds, `Never` never fits `OnRequest`
    /// or `Untrusted`, `OnRequest` never fits `Untrusted`, and `Never` is
    /// incomparable with `OnRequest`/`Untrusted` unless `prior` has `Unrestricted`
    /// writes.
    /// Domain: All 144^2 representable `AccessMode` pairs.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn within_forbids_review_policy_escalation() {
        let next: AccessMode = kani::any();
        let prior: AccessMode = kani::any();

        if next.within(prior) {
            match (next.review, prior.review) {
                (Review::Never, Review::OnRequest | Review::Untrusted) => {
                    panic!("Never review must not fit within OnRequest or Untrusted");
                }
                (Review::OnRequest, Review::Untrusted) => {
                    panic!("OnRequest review must not fit within Untrusted");
                }
                (Review::OnRequest | Review::Untrusted, Review::Never) => {
                    assert_eq!(prior.writes, WriteScope::Unrestricted);
                }
                _ => {}
            }
        }
    }

    /// Contract: `limited_to` gives canonical access within the ceiling, equal to
    /// the mode exactly when the mode already fits, and never wider than the mode
    /// in write scope, network access or automatic review. `while_planning` gives
    /// canonical read-only access within its mode.
    /// Domain: All 60^2 canonical `AccessMode` pairs.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn limited_and_planning_access_stay_within_their_ceiling() {
        let mode = any_canonical_mode();
        let ceiling = any_canonical_mode();
        for (held, ceiling) in [
            (mode.limited_to(ceiling), ceiling),
            (mode.limited_to(ceiling.while_planning()), ceiling.while_planning()),
        ] {
            assert!(held.within(ceiling));
            assert_eq!(held == mode, mode.within(ceiling));
            assert!(held.writes <= mode.writes);
            assert!(mode.network || !held.network);
            assert!(mode.automatic || !held.automatic);
            assert!(held.writes != WriteScope::ReadOnly || !held.network);
            assert!(held.writes != WriteScope::Unrestricted || held.network);
            assert!(held.writes == WriteScope::Workspace || !held.exclude_tmp && !held.exclude_tmpdir);
        }
        assert_eq!(ceiling.while_planning().writes, WriteScope::ReadOnly);
        assert!(ceiling.while_planning().within(ceiling));
    }

    /// Contract: Every single-step canonical tightening strictly fits within `prior`
    /// (`tighter.within(prior)` and `!prior.within(tighter)`): disabling `automatic`,
    /// disabling `network` on `Workspace`, stepping `Unrestricted` down to
    /// `Workspace`, stepping `Workspace` down to `ReadOnly`, tightening `OnRequest`
    /// to `Untrusted`, and adding `/tmp` or `$TMPDIR` exclusions on `Workspace`.
    /// Together with reflexivity, transitivity, and the top-ceiling proof, this
    /// characterizes the allow direction over all 60^2 canonical pairs.
    /// Domain: All 60 canonical `AccessMode` values.
    /// Assumptions / bounds: None; full canonical domain.
    #[kani::proof]
    fn within_permits_every_single_step_canonical_tightening() {
        let prior = any_canonical_mode();

        if prior.automatic {
            let tighter = AccessMode {
                automatic: false,
                ..prior
            };
            assert!(tighter.within(prior));
            assert!(!prior.within(tighter));
        }

        if prior.review == Review::OnRequest {
            let tighter = AccessMode {
                review: Review::Untrusted,
                ..prior
            };
            assert!(tighter.within(prior));
            assert!(!prior.within(tighter));
        }

        match prior.writes {
            WriteScope::Unrestricted => {
                let tighter = AccessMode {
                    writes: WriteScope::Workspace,
                    network: true,
                    exclude_tmp: false,
                    exclude_tmpdir: false,
                    ..prior
                };
                assert!(tighter.within(prior));
                assert!(!prior.within(tighter));
            }
            WriteScope::Workspace => {
                let read_only = AccessMode {
                    writes: WriteScope::ReadOnly,
                    network: false,
                    exclude_tmp: false,
                    exclude_tmpdir: false,
                    ..prior
                };
                assert!(read_only.within(prior));
                assert!(!prior.within(read_only));

                if prior.network {
                    let no_net = AccessMode {
                        network: false,
                        ..prior
                    };
                    assert!(no_net.within(prior));
                    assert!(!prior.within(no_net));
                }
                if !prior.exclude_tmp {
                    let no_tmp = AccessMode {
                        exclude_tmp: true,
                        ..prior
                    };
                    assert!(no_tmp.within(prior));
                    assert!(!prior.within(no_tmp));
                }
                if !prior.exclude_tmpdir {
                    let no_tmpdir = AccessMode {
                        exclude_tmpdir: true,
                        ..prior
                    };
                    assert!(no_tmpdir.within(prior));
                    assert!(!prior.within(no_tmpdir));
                }
            }
            WriteScope::ReadOnly => {}
        }
    }

    /// Contract: `unrestricted+automatic` is the unique top ceiling over all
    /// canonical modes, and plain `unrestricted` (`automatic == false`) admits
    /// every canonical non-automatic mode and no automatic mode.
    /// Domain: All 60 canonical `AccessMode` values.
    /// Assumptions / bounds: None; full canonical domain.
    #[kani::proof]
    fn within_top_ceilings_admit_matching_canonical_modes() {
        let top = AccessMode {
            writes: WriteScope::Unrestricted,
            review: Review::Never,
            automatic: true,
            network: true,
            exclude_tmp: false,
            exclude_tmpdir: false,
        };
        let manual_top = AccessMode {
            automatic: false,
            ..top
        };

        let mode = any_canonical_mode();
        assert!(mode.within(top));
        if top.within(mode) {
            assert_eq!(mode, top);
        }
        assert_eq!(mode.within(manual_top), !mode.automatic);
    }

    /// Contract: Read-only non-automatic `Never` review access fits within a
    /// canonical mode if and only if that mode also uses `Review::Never`.
    /// Domain: All 60 canonical `AccessMode` values.
    /// Assumptions / bounds: None; full canonical domain.
    #[kani::proof]
    fn read_only_no_request_review_access_fits_iff_prior_has_never_review() {
        let review_access = AccessMode {
            writes: WriteScope::ReadOnly,
            review: Review::Never,
            automatic: false,
            network: false,
            exclude_tmp: false,
            exclude_tmpdir: false,
        };
        let prior = any_canonical_mode();
        assert_eq!(review_access.within(prior), prior.review == Review::Never);
    }

    /// Contract: For any two workspace modes that agree on `review`, `automatic`,
    /// and `network`, `next.within(prior)` holds if and only if `next` preserves
    /// every temp-directory exclusion set on `prior`.
    /// Domain: All workspace `AccessMode` pairs sharing `(review, automatic, network)`.
    /// Assumptions / bounds: None; full domain.
    #[kani::proof]
    fn workspace_temp_exclusions_only_tighten() {
        let review: Review = kani::any();
        let automatic: bool = kani::any();
        let network: bool = kani::any();
        let next = AccessMode {
            writes: WriteScope::Workspace,
            review,
            automatic,
            network,
            exclude_tmp: kani::any(),
            exclude_tmpdir: kani::any(),
        };
        let prior = AccessMode {
            writes: WriteScope::Workspace,
            review,
            automatic,
            network,
            exclude_tmp: kani::any(),
            exclude_tmpdir: kani::any(),
        };

        let expected = (!prior.exclude_tmp || next.exclude_tmp) && (!prior.exclude_tmpdir || next.exclude_tmpdir);
        assert_eq!(next.within(prior), expected);
    }
}
