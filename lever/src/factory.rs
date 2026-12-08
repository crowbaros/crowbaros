//! Production [`HarnessFactory`] routing instances to their adapter.

use crate::acp::AcpHarness;
use crate::claude::ClaudeHarness;
use crate::harness::{Harness, HarnessConfig, HarnessDialect, HarnessFactory, HarnessLaunchOptions, HarnessSpawnError};

/// Production [`HarnessFactory`] routing Claude Code instances to
/// [`ClaudeHarness`] and ACP instances to [`AcpHarness`].
#[derive(Debug, Default, Clone, Copy)]
pub struct ProductionHarnessFactory;

impl HarnessFactory for ProductionHarnessFactory {
    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        match config.dialect.unwrap_or_default() {
            HarnessDialect::ClaudeCode => Ok(Box::new(ClaudeHarness::spawn_with_options(config, options)?)),
            HarnessDialect::OpenCodeAcp | HarnessDialect::GenericAcp => {
                Ok(Box::new(AcpHarness::spawn_with_options(config, options)?))
            }
        }
    }
}
