use std::{collections::BTreeMap, sync::Arc};

use chrono::{DateTime, Utc};

use crate::domain::authentication::AuthCachePort;
use crate::domain::membership::{grant_target, License};
use crate::infrastructure::postgres::memberships::MembershipStore;

pub enum Error {
    Invalid,
    Conflict,
    Unavailable,
}

pub struct Memberships {
    pub store: MembershipStore,
    pub apps: BTreeMap<String, String>,
    pub cache: Arc<dyn AuthCachePort>,
}

fn normalized_email(raw: &str) -> Result<String, Error> {
    let email = raw.trim().to_ascii_lowercase();
    let (local, host) = email.split_once('@').ok_or(Error::Invalid)?;
    if email.len() > 255
        || local.is_empty()
        || host.is_empty()
        || host.contains('@')
        || !email.bytes().all(|c| c.is_ascii_graphic())
    {
        return Err(Error::Invalid);
    }
    Ok(email)
}

impl Memberships {
    pub async fn list(
        &self,
        raw_email: &str,
    ) -> Result<(Vec<String>, Vec<(String, License)>), Error> {
        let email = normalized_email(raw_email)?;
        let names: Vec<_> = self.apps.values().cloned().collect();
        let by_type = self.store.lookup(&email, &names).await?;
        let mut apps = Vec::new();
        let mut memberships = Vec::new();
        for (app, name) in &self.apps {
            if let Some(rows) = by_type.get(name) {
                if grant_target(rows).is_ok() {
                    apps.push(app.clone());
                }
                if let Some(license) = rows.first() {
                    memberships.push((app.clone(), *license));
                }
            }
        }
        Ok((apps, memberships))
    }

    pub async fn grant(
        &self,
        raw_email: &str,
        app: &str,
        months: u32,
        operation: &str,
    ) -> Result<DateTime<Utc>, Error> {
        let email = normalized_email(raw_email)?;
        let name = self.apps.get(app).ok_or(Error::Invalid)?;
        if !matches!(months, 1 | 3 | 6 | 12)
            || operation.is_empty()
            || operation.len() > 128
            || !operation.bytes().all(|c| c.is_ascii_graphic())
        {
            return Err(Error::Invalid);
        }
        let (expires_at, eviction) = self
            .store
            .grant(&email, app, name, months, operation)
            .await?;
        if let Some((key, device)) = eviction {
            self.cache.invalidate(&key, &device).await;
        }
        Ok(expires_at)
    }
}
