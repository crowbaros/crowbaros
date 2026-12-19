pub(crate) use crowbar_protocol::lever::{ImageToolPolicy, deferral_refusal_for_call, evaluate_in_thread_policy};

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{
        CapabilityAvailability, CapabilityBackend, CapabilityResolvedTarget, CapabilityTarget,
        ImageGenerationStatusWire,
    };

    fn ready_harness(instance: &str, name: &str) -> ImageGenerationStatusWire {
        ImageGenerationStatusWire {
            state: CapabilityAvailability::Ready,
            configured: CapabilityTarget::Harness {
                instance: instance.into(),
            },
            resolved: Some(CapabilityResolvedTarget::Harness {
                instance: instance.into(),
                name: name.into(),
                model: Some("gemini-4-neon".into()),
                capability_label: Some("image-generator".into()),
            }),
            reason: None,
            reason_code: None,
            providers: Vec::new(),
            harnesses: Vec::new(),
        }
    }

    fn ready_provider(provider: &str, name: &str, model: &str) -> ImageGenerationStatusWire {
        ImageGenerationStatusWire {
            state: CapabilityAvailability::Ready,
            configured: CapabilityTarget::Provider {
                provider: provider.into(),
                model: Some(model.into()),
            },
            resolved: Some(CapabilityResolvedTarget::Provider {
                provider: provider.into(),
                provider_name: name.into(),
                model: model.into(),
            }),
            reason: None,
            reason_code: None,
            providers: Vec::new(),
            harnesses: Vec::new(),
        }
    }

    #[test]
    fn in_thread_deferral_matrix_covers_all_harness_and_backend_combinations() {
        let agy_target = ready_harness("builtin-antigravity", "Antigravity");
        let agy_alt_target = ready_harness("antigravity-work", "Antigravity Work");
        let openai_target = ready_provider("openai", "OpenAI Images", "gpt-image-1");
        let gemini_target = ready_provider("gemini", "Google Gemini", "gemini-2.5-flash-image");
        let local_target = ready_provider("local-sd", "Local Flux", "flux-dev");

        let same = evaluate_in_thread_policy("builtin-antigravity", Some("image-generator"), &agy_target);
        assert_eq!(
            same,
            ImageToolPolicy::DeferToNative {
                instance_id: "builtin-antigravity".into(),
                native_tool: "image-generator",
            }
        );
        assert!(deferral_refusal_for_call(&same, None, None).is_some());
        assert!(deferral_refusal_for_call(&same, None, Some("builtin-antigravity")).is_some());
        assert!(
            deferral_refusal_for_call(&same, Some(CapabilityBackend::Harness), Some("builtin-antigravity")).is_some()
        );
        assert!(
            deferral_refusal_for_call(&same, Some(CapabilityBackend::Provider), Some("builtin-antigravity")).is_none()
        );
        assert!(deferral_refusal_for_call(&same, None, Some("openai")).is_none());

        for target in [&openai_target, &gemini_target, &local_target, &agy_alt_target] {
            let policy = evaluate_in_thread_policy("builtin-antigravity", Some("image-generator"), target);
            assert!(
                matches!(
                    policy,
                    ImageToolPolicy::Expose {
                        steer_to_lever_backend: true,
                        ..
                    }
                ),
                "expected steered Expose for {target:?}, got {policy:?}"
            );
            assert!(deferral_refusal_for_call(&policy, None, None).is_none());
        }

        for caller in ["claude-code", "builtin-codex", "opencode", "custom-acp"] {
            for target in [&agy_target, &openai_target, &gemini_target, &local_target] {
                let policy = evaluate_in_thread_policy(caller, None, target);
                assert!(
                    matches!(
                        policy,
                        ImageToolPolicy::Expose {
                            steer_to_lever_backend: false,
                            ..
                        }
                    ),
                    "expected Expose for caller {caller} with {target:?}, got {policy:?}"
                );
            }
        }

        for state in [CapabilityAvailability::Off, CapabilityAvailability::Unavailable] {
            let status = ImageGenerationStatusWire {
                state,
                configured: CapabilityTarget::Off,
                resolved: None,
                reason: Some("Off".into()),
                reason_code: None,
                providers: Vec::new(),
                harnesses: Vec::new(),
            };
            assert!(matches!(
                evaluate_in_thread_policy("opencode", None, &status),
                ImageToolPolicy::Unavailable { .. }
            ));
        }
    }
}
