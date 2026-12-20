use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use crate::{
    State,
    event_loop::{TimerId, TimerKey},
    json::{Value, quote},
    layout::Placement,
    model::{
        output::{ModeTrial, Output, TrialPhase, valid_scale_120},
        redraw::monotonic_ns,
    },
};

fn output_name(request: &BTreeMap<String, Value>) -> Result<&str, String> {
    match request.get("name") {
        Some(Value::String(name)) if !name.is_empty() => Ok(name),
        _ => Err("an output is named by its name".into()),
    }
}

impl State {
    fn output_request(&self, request: &BTreeMap<String, Value>) -> Result<(&Output, Placement), String> {
        if self.output_trial_active() {
            return Err("confirm or revert the display mode first".into());
        }
        let name = output_name(request)?;
        let output = self
            .outputs
            .iter()
            .find(|output| output.name == name)
            .ok_or_else(|| format!("no output {name:?}"))?;
        let mut wanted = crate::layout::placement_of(request)?;
        if let Some(scale) = wanted.scale_120
            && !valid_scale_120(scale)
        {
            return Err(format!("a scale is from 120 to 360 in steps of 6, not {scale}"));
        }
        if let Some((width, height, refresh)) = wanted.mode {
            let mode = output
                .modes
                .iter()
                .find(|(w, h, r)| (*w, *h) == (width, height) && (refresh == 0 || *r == refresh))
                .copied()
                .ok_or_else(|| format!("{name} has no mode {width}x{height} at {refresh} mHz"))?;
            wanted.mode = Some(mode);
        }
        Ok((output, wanted))
    }

    pub(super) fn configure_output(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let (output, wanted) = self.output_request(request)?;
        let number = output.number;
        if let Some(mode) = wanted.mode
            && mode != output.mode()
        {
            self.switch_output_mode(number, mode, wanted.scale_120)?;
        } else if let Some(scale) = wanted.scale_120 {
            self.set_output_scale(number, scale)?;
        }
        if let Some(position) = wanted.position {
            self.set_output_position(number, position);
        }
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return Err("display disconnected".into());
        };
        if wanted.mode.is_some() {
            output.mode_unconfirmed = false;
        }
        self.layout.clear_pending(number);
        self.layout.set(&output.identity, self.layout.placement(output));
        Ok(())
    }

    pub(super) fn trial_output(
        &mut self,
        request: &BTreeMap<String, Value>,
        duration: Duration,
    ) -> Result<String, String> {
        let (output, wanted) = self.output_request(request)?;
        let mode = wanted.mode.ok_or("a trial names a display mode")?;
        if !matches!(request.get("refresh"), Some(Value::Number(refresh)) if *refresh == i64::from(mode.2)) {
            return Err("a trial names the exact refresh rate".into());
        }
        if output.mode() == mode {
            return Err("the display already shows this mode".into());
        }
        let number = output.number;
        let previous = output.mode();
        if !output.modes.contains(&previous) {
            return Err("the monitor no longer offers the current mode for rollback".into());
        }
        let positions = self.outputs.iter().map(|o| (o.number, o.position)).collect();
        self.flush_pending_layout_persist();
        self.switch_output_mode(number, mode, None)?;
        self.reset_scale_scroll();
        let deadline_ns = monotonic_ns().saturating_add(duration.as_nanos() as u64);
        let timer = self.set_timer(Instant::now() + duration, TimerKey::OutputTrial(number));
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            self.cancel_timer(timer);
            return Err("display disconnected".into());
        };
        output.trial = Some(ModeTrial {
            previous,
            applied: mode,
            positions,
            deadline_ns,
            timer,
            phase: TrialPhase::Testing,
            restore_failures: 0,
        });
        Ok(format!(
            r#"{{"reply":"output_trial","name":{},"deadline_ns":{deadline_ns}}}"#,
            quote(&output.name)
        ))
    }

    pub(super) fn decide_output_trial(&mut self, request: &BTreeMap<String, Value>, keep: bool) -> Result<(), String> {
        let name = output_name(request)?;
        let Some(Value::Number(deadline_ns)) = request.get("deadline_ns") else {
            return Err("a display decision names the trial deadline".into());
        };
        let deadline_ns = u64::try_from(*deadline_ns).map_err(|_| "invalid trial deadline")?;
        let active = self
            .outputs
            .iter()
            .find(|output| output.name == name)
            .and_then(|output| output.trial.as_ref().map(|trial| (output, trial)))
            .filter(|(_, trial)| trial.deadline_ns == deadline_ns);
        let Some((output, trial)) = active else {
            return if keep {
                Err("this display trial is no longer active".into())
            } else {
                Ok(())
            };
        };
        let number = output.number;
        if !keep {
            return self.revert_output_trial(number);
        }
        if trial.reverting() || monotonic_ns() >= deadline_ns || !self.timer_is_set(trial.timer) {
            return Err("this display trial has expired".into());
        }
        if !output.modes.contains(&output.mode()) {
            return Err("the monitor no longer offers this display mode".into());
        }
        if !self.backend.as_ref().is_some_and(|backend| backend.mode_ready(number)) {
            return Err("the display has not switched to this mode".into());
        }
        let shifted = self.outputs.iter().filter(|other| {
            trial
                .positions
                .iter()
                .any(|&(id, before)| other.number == id && other.position != before)
        });
        self.layout
            .confirm(output, shifted)
            .map_err(|error| format!("could not save the display mode: {error}"))?;
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) {
            output.mode_unconfirmed = false;
        }
        self.finish_output_trial(number, false);
        Ok(())
    }

    pub(crate) fn output_trial_expired(&mut self, number: u64) {
        let Some(trial) = self
            .outputs
            .iter()
            .find(|o| o.number == number)
            .and_then(|o| o.trial.as_ref())
        else {
            return;
        };
        if !self.timer_is_set(trial.timer)
            && let Err(error) = self.revert_output_trial(number)
        {
            crate::log::warning!("could not revert the display mode: {error}");
        }
    }

    fn revert_output_trial(&mut self, number: u64) -> Result<(), String> {
        let Some(output) = self.outputs.iter().find(|o| o.number == number) else {
            return Ok(());
        };
        let current = output.mode();
        let Some(trial) = &output.trial else {
            return Ok(());
        };
        let preferred = self.backend.as_ref().and_then(|backend| backend.preferred_mode(number));
        let target = trial.restore_mode(&output.modes, preferred);
        self.schedule_output_revert(number, Duration::from_secs(1));
        let result = if current == target {
            self.queue_redraw(number);
            Ok(())
        } else {
            self.switch_output_mode(number, target, None)
        };
        if result.is_ok() && self.backend.as_ref().is_some_and(|backend| backend.mode_ready(number)) {
            self.output_mode_shown(number);
            return Ok(());
        }
        if result.is_err() {
            self.restore_refused(number);
        }
        result
    }

    fn restore_refused(&mut self, number: u64) {
        if let Some(trial) = self
            .outputs
            .iter_mut()
            .find(|o| o.number == number)
            .and_then(|o| o.trial.as_mut())
            && trial.phase == TrialPhase::Restoring
        {
            trial.phase = TrialPhase::RestoreRefused;
            trial.restore_failures = trial.restore_failures.saturating_add(1);
        }
    }

    fn switch_output_mode(&mut self, number: u64, mode: (i32, i32, i32), scale: Option<u32>) -> Result<(), String> {
        let Some(mut backend) = self.backend.take() else {
            return Err("no backend to show the mode".into());
        };
        let result = backend.set_mode(self, number, mode);
        if self.backend.is_none() {
            self.backend = Some(backend);
        }
        result?;
        self.set_output_mode(number, mode, scale);
        Ok(())
    }

    pub(crate) fn retry_modeset(&mut self, number: u64) {
        if let Some(output) = self.outputs.iter().find(|o| o.number == number)
            && output.modeset_retry.is_some_and(|timer| !self.timer_is_set(timer))
            && output.trial.is_none()
            && self.backend.as_ref().is_some_and(|backend| !backend.mode_ready(number))
        {
            self.queue_redraw(number);
        }
    }

    pub(crate) fn recover_failed_modeset(
        &mut self,
        number: u64,
        failed: (i32, i32, i32),
        attempt: Option<TimerId>,
        fallbacks: &[(i32, i32, i32)],
    ) {
        let Some(index) = self.outputs.iter().position(|output| output.number == number) else {
            return;
        };
        let output = &self.outputs[index];
        if output.mode() != failed
            || output.trial.as_ref().map(|trial| trial.timer) != attempt
            || self.backend.as_ref().is_none_or(|backend| backend.mode_ready(number))
        {
            return;
        }
        if let Some(trial) = &output.trial {
            if trial.reverting() {
                self.restore_refused(number);
                return;
            }
            if let Err(error) = self.revert_output_trial(number) {
                crate::log::warning!("could not revert the refused display mode: {error}");
            }
            return;
        }
        if fallbacks.is_empty() {
            if output.modeset_retry.is_none() {
                let at = Instant::now() + Duration::from_millis(100);
                self.outputs[index].modeset_retry = Some(self.set_timer(at, TimerKey::RetryModeset(number)));
            }
            return;
        }
        self.preserve_saved_mode(number);
        for &fallback in fallbacks {
            match self.switch_output_mode(number, fallback, None) {
                Ok(()) => return,
                Err(error) => crate::log::warning!("could not light a fallback mode: {error}"),
            }
        }
        self.queue_redraw(number);
    }
}
