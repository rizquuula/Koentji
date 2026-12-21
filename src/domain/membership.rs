//! Membership policy for one verified email and one mapped subscription.
use chrono::{DateTime, Months, Utc};

#[derive(Clone, Copy)]
pub struct License {
    pub id: i32,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

impl License {
    pub fn status(&self, now: DateTime<Utc>) -> &'static str {
        if self.revoked {
            "revoked"
        } else if self.expires_at.is_some_and(|expiry| expiry <= now) {
            "expired"
        } else {
            "active"
        }
    }
}

// A revoked predecessor does not block a distinct replacement. Never pick
// between multiple live rows, restore a revocation or shorten permanent access.
pub fn grant_target(licenses: &[License]) -> Result<Option<License>, ()> {
    let mut available = licenses.iter().filter(|item| !item.revoked);
    match (available.next(), available.next()) {
        (None, None) if licenses.is_empty() => Ok(None),
        (Some(item), None) if item.expires_at.is_some() => Ok(Some(*item)),
        _ => Err(()),
    }
}

pub fn expiry(target: Option<License>, now: DateTime<Utc>, months: u32) -> Option<DateTime<Utc>> {
    let base = target
        .and_then(|item| item.expires_at)
        .unwrap_or(now)
        .max(now);
    base.checked_add_months(Months::new(months))
}
