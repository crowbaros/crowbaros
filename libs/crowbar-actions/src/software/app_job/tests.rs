use super::*;
use crate::error::ErrorKind;
use crate::job::JobState;
use proptest::prelude::*;

fn requests() -> [JobRequest; 6] {
    let name = || "tool".to_string();
    let packages = || vec!["tree".to_string()];
    [
        JobRequest::Install {
            name: name(),
            revision: String::new(),
            release: None,
        },
        JobRequest::Update { name: name() },
        JobRequest::Remove {
            name: name(),
            trash: true,
        },
        JobRequest::InstallPackages { packages: packages() },
        JobRequest::RemovePackages { packages: packages() },
        JobRequest::AddWebsite {
            address: "example.org".into(),
            name: name(),
            icon: None,
        },
    ]
}

#[test]
fn a_request_that_is_not_for_one_app_or_names_no_package_is_refused_before_anything_starts() {
    let packages = |names: &[&str]| names.iter().map(ToString::to_string).collect();
    for request in [
        JobRequest::UpdateEverything {
            without_snapshot: false,
        },
        JobRequest::InstallPackages {
            packages: packages(&[]),
        },
        JobRequest::InstallPackages {
            packages: packages(&["--repository"]),
        },
        JobRequest::RemovePackages {
            packages: packages(&["tree", ""]),
        },
    ] {
        assert_eq!(
            start(&request).unwrap_err().kind,
            ErrorKind::InvalidInput,
            "{request:?}"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn a_job_can_be_called_off_only_until_it_goes_past_its_ask_or_installs_with_none(
        request in 0..requests().len(),
        kind in prop::sample::select(vec![AppKind::Download, AppKind::Void]),
        reached in prop::collection::btree_set(0..5_usize, 0..5),
        fails in any::<bool>(),
    ) {
        let request = requests()[request].clone();
        let steps = steps_of(&request, Some(kind)).unwrap();
        let at = |name| steps.iter().position(|step| *step == name);
        let ask = at(StepName::Ask);
        let changes = ask.map_or_else(|| at(StepName::Install).unwrap(), |ask| ask + 1);
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::at(dir.path().join("jobs"));
        let new = NewJob { request, title: "Tool".into(), steps: steps.to_vec(), update: None };
        let tell = Teller {
            writer: Arc::new(jobs.hold().unwrap().begin(JobKind::App, new).unwrap()),
            tether: None,
            packages: Mutex::default(),
        };
        let read = || jobs.read::<AppResult>(JobKind::App).unwrap().unwrap();
        for at in reached.into_iter().filter(|at| *at < steps.len()) {
            tell.report(Progress::Step(steps[at]));
            let (job, state) = read();
            prop_assert_eq!(job.can_stop, at < changes);
            prop_assert_eq!(state == JobState::Running, at >= changes);
            prop_assert_eq!(state == JobState::Asking, Some(at) == ask);
            for (other, step) in job.steps.iter().enumerate() {
                let expected = match other.cmp(&at) {
                    std::cmp::Ordering::Less => matches!(step.state, StepState::Done | StepState::Skipped),
                    std::cmp::Ordering::Equal => step.state == StepState::Running,
                    std::cmp::Ordering::Greater => step.state == StepState::Waiting,
                };
                prop_assert!(expected, "{:?} while at {}", job.steps, at);
            }
        }
        let next = NextStep { label: "Sign in".into(), says: "One step left.".into() };
        let went = if fails { Err(ActionError::unavailable("no network")) } else { Ok(Went::Installed(Some(next.clone()))) };
        tell.finish(&went);
        let (job, state) = read();
        prop_assert_eq!(state, JobState::Finished);
        let ended = |step: &Step| !matches!(step.state, StepState::Running | StepState::Waiting);
        prop_assert!(job.steps.iter().all(ended));
        prop_assert_eq!(job.steps.iter().any(|step| step.state == StepState::Failed) && !fails, false);
        let result = job.result.unwrap();
        prop_assert_eq!(result.outcome == AppOutcome::Done, !fails);
        prop_assert_eq!(result.next, (!fails).then_some(next));
    }
}
