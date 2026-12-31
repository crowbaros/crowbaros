use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageAmount {
    pub amount: String,
    pub unit: String,
}

impl UsageAmount {
    pub fn new(amount: f64, unit: &str) -> Option<Self> {
        if !amount.is_finite()
            || amount < 0.
            || !((unit.len() == 3 && unit.bytes().all(|b| b.is_ascii_uppercase())) || unit == "credits")
        {
            return None;
        }
        let text = amount.to_string();
        (text.len() <= 40).then(|| Self {
            amount: text,
            unit: unit.into(),
        })
    }

    fn label(&self) -> String {
        format!("{} {}", self.amount, self.unit)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", content = "count", rename_all = "kebab-case")]
pub enum ReportedTokens {
    Session(u64),
    Result(u64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<ReportedTokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_cost: Option<UsageAmount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_estimate: Option<UsageAmount>,
}

impl ActivityUsage {
    pub fn is_unknown(&self) -> bool {
        self.tokens.is_none() && self.session_cost.is_none() && self.result_estimate.is_none()
    }

    pub fn description(&self) -> String {
        let tokens = match self.tokens {
            Some(ReportedTokens::Session(n)) => format!("Reported session tokens {n}"),
            Some(ReportedTokens::Result(n)) => format!("Reported tokens in last result {n}"),
            None => "Tokens unknown".into(),
        };
        let reported = self.session_cost.as_ref().map_or_else(
            || "Cost unknown".into(),
            |amount| format!("Reported session cost {}", amount.label()),
        );
        let estimate = self.result_estimate.as_ref().map_or_else(
            || "Estimate unknown".into(),
            |amount| format!("Estimated total {}", amount.label()),
        );
        format!("{tokens} · {reported} · {estimate}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_activity_separates_unpriced_usage_reported_cost_and_an_estimate() {
        let mut usage = ActivityUsage {
            tokens: Some(ReportedTokens::Session(300)),
            ..Default::default()
        };
        assert_eq!(
            usage.description(),
            "Reported session tokens 300 · Cost unknown · Estimate unknown"
        );
        usage.session_cost = UsageAmount::new(0., "EUR");
        assert!(
            usage
                .description()
                .contains("Reported session cost 0 EUR · Estimate unknown")
        );
        usage.result_estimate = UsageAmount::new(0.00000123, "USD");
        assert_eq!(
            usage.description(),
            "Reported session tokens 300 · Reported session cost 0 EUR · Estimated total 0.00000123 USD"
        );
        usage.session_cost = None;
        assert!(usage.description().contains("Cost unknown · Estimated total"));
        assert!(UsageAmount::new(2.5, "credits").is_some());
        for amount in [f64::NAN, f64::INFINITY, -0.5, f64::MAX] {
            assert!(UsageAmount::new(amount, "USD").is_none());
        }
        for unit in ["", "usd", "EUR\n", "extra detail"] {
            assert!(UsageAmount::new(1., unit).is_none());
        }
    }
}
