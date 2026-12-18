use super::State;
use crate::models::{AuthenticationKey, RateLimitInterval, SubscriptionType};
use chrono::{Duration, Utc};

pub(super) fn sample() -> State {
    let now = Utc::now();
    let created = now - Duration::days(120);
    let intervals = [
        ("Hourly", 3600),
        ("Daily", 86400),
        ("Weekly", 604800),
        ("Monthly", 2592000),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (label, seconds))| RateLimitInterval {
        id: i as i32 + 1,
        name: label.to_lowercase(),
        display_name: label.into(),
        duration_seconds: seconds,
        is_active: label != "Monthly",
        created_at: created,
        updated_at: created,
    })
    .collect();
    let plans: Vec<_> = [
        ("Free", 6_000.),
        ("Basic", 15_000.),
        ("Pro", 50_000.),
        ("Enterprise", 200_000.),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (label, amount))| SubscriptionType {
        id: i as i32 + 1,
        name: label.to_lowercase(),
        display_name: label.into(),
        rate_limit_amount: amount,
        rate_limit_interval_id: 2,
        is_active: true,
        created_at: created,
        updated_at: created,
    })
    .collect();
    let owners = [
        "Maya Chen",
        "Robin Smith",
        "Jordan Reed",
        "Alex Rivera",
        "Avery Brooks",
        "Sam Taylor",
        "Chiara Wells",
        "Riley Davis",
        "Max Turner",
        "Morgan Lee",
        "Jamie Singh",
        "Casey Ellis",
    ];
    let mut state = State {
        keys: Vec::new(),
        hide_revoked: false,
        plans,
        intervals,
        activity: Vec::new(),
    };
    for i in 0..36 {
        let id = i + 1;
        let plan = &state.plans[[0, 2, 1, 2, 3, 0, 1][i as usize % 7]];
        let owner = owners[i as usize % owners.len()];
        let age = 35 - i;
        let created_at = now - Duration::hours(1 + i64::from(age * 17 + age % 5 * 6));
        let unclaimed = i % 10 == 0;
        let idle = unclaimed || i % 9 == 0;
        let deleted = i % 11 == 0;
        let expires = match i % 8 {
            0 | 5 => None,
            1 => Some(-1),
            _ => Some(1 + i64::from(age * age % 109)),
        };
        let updated_at = now - Duration::minutes(8 + i64::from(age * 19));
        let remaining = if idle {
            plan.rate_limit_amount
        } else {
            (plan.rate_limit_amount * f64::from(i * 31 % 100) / 100.).round()
        };
        let enrolled = i % 4 < 2;
        let key = AuthenticationKey {
            id,
            key: format!("mock_sample_{id:04}_{:04x}", id * 1583),
            device_id: if unclaimed {
                "-".into()
            } else {
                format!("studio-laptop-{id:04}")
            },
            last_auth_version: if enrolled {
                Some(3)
            } else if idle {
                None
            } else {
                Some(1 + (i % 2) as i16)
            },
            v3_installation_id: enrolled.then(|| format!("demo_installation_{id:04}")),
            v3_previously_enrolled: enrolled || i % 4 == 2,
            subscription: Some(plan.name.clone()),
            subscription_type_id: Some(plan.id),
            rate_limit_interval_id: Some(plan.rate_limit_interval_id),
            rate_limit_daily: plan.rate_limit_amount,
            rate_limit_remaining: remaining,
            rate_limit_updated_at: (!idle).then_some(updated_at),
            username: (!unclaimed).then(|| owner.into()),
            email: (!unclaimed)
                .then(|| format!("{}@example.test", owner.to_lowercase().replace(' ', "."))),
            created_by: Some("Demo".into()),
            updated_by: None,
            deleted_by: deleted.then(|| "Demo".into()),
            created_at,
            updated_at,
            expired_at: expires.map(|days| now + Duration::days(days)),
            deleted_at: deleted.then_some(updated_at),
        };
        state.record(if deleted { "KeyRevoked" } else { "KeyIssued" }, &key);
        state.activity[0].occurred_at = if deleted { updated_at } else { created_at };
        state.keys.push(key);
    }
    state
        .activity
        .sort_by_key(|entry| std::cmp::Reverse(entry.occurred_at));
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_has_pagination_and_all_key_states() {
        let state = sample();
        assert!(state.keys.len() > 20);
        for status in ["active", "revoked", "expired"] {
            assert!(state.keys.iter().any(|k| k.status() == status));
        }
        assert!(state.keys.iter().all(|k| k.key.starts_with("mock_")));
        let saved = serde_json::to_string(&state).unwrap();
        let restored: State = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.keys.len(), state.keys.len());
    }
}
