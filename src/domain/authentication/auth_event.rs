use chrono::{DateTime, Utc};

/// One observable `/v1/auth` outcome, ready for downstream analytics
/// storage. Fire-and-forget: emitting must never block the hot path.
/// Identity is limited to a database row ID. Raw license credentials and
/// caller-supplied device strings cannot enter the analytics event.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthEvent {
    pub occurred_at: DateTime<Utc>,
    /// Matches `IssuedKeyId(i32)` — stored as i64 for ClickHouse Int64.
    /// Zero means no authoritative identity was returned for this outcome.
    pub auth_key_id: i64,
    pub usage: f64,
    pub remaining_after: f64,
    pub decision: AuthEventDecision,
    pub denial_reason: Option<&'static str>,
    pub latency_us: u32,
}

impl AuthEvent {
    /// Non-secret label for the existing ClickHouse `auth_key` column.
    pub fn key_label(&self) -> String {
        self.identity_label("key")
    }

    /// Non-secret label for the existing ClickHouse `device_id` column.
    /// The legacy license row, rather than a client fingerprint, is the
    /// analytics identity. Outcomes without a known row share one label.
    pub fn device_label(&self) -> String {
        self.identity_label("device")
    }

    fn identity_label(&self, kind: &str) -> String {
        if self.auth_key_id > 0 {
            format!("{kind}:{}", self.auth_key_id)
        } else {
            "unknown".to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthEventDecision {
    Allowed,
    Denied,
}

impl AuthEventDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_as_str_round_trip() {
        assert_eq!(AuthEventDecision::Allowed.as_str(), "allowed");
        assert_eq!(AuthEventDecision::Denied.as_str(), "denied");
    }
}
