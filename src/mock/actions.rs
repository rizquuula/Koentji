use super::{load, save, State};
use crate::domain::authentication::{DeviceId, RateLimitAmount, RateLimitWindow};
use crate::models::*;
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use leptos::prelude::ServerFnError;
use std::{cmp::Reverse, collections::BTreeMap};

const PAGE_SIZE: i32 = 20;
const ADMIN: &str = "Demo";

pub async fn set_hide_revoked(hide_revoked: bool) -> Result<(), ServerFnError> {
    let mut state = load();
    state.hide_revoked = hide_revoked;
    save(&state)
}

pub async fn list_keys(
    page: i32,
    search: String,
    subscription: String,
    status: String,
) -> Result<KeyListResponse, ServerFnError> {
    let state = load();
    let plan_id = state
        .plans
        .iter()
        .find(|plan| plan.name == subscription)
        .map(|plan| plan.id);
    let search = search.to_lowercase();
    let now = Utc::now();
    let expiring_by = now + TimeDelta::days(90);
    let mut keys: Vec<_> = state
        .keys
        .into_iter()
        .filter(|key| {
            search.is_empty()
                || [
                    Some(key.device_id.as_str()),
                    key.username.as_deref(),
                    key.email.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|field| field.to_lowercase().contains(&search))
        })
        .filter(|key| {
            subscription.is_empty()
                || key.subscription.as_deref() == Some(subscription.as_str())
                || (plan_id.is_some() && key.subscription_type_id == plan_id)
        })
        .filter(|key| match status.as_str() {
            "active" => key.deleted_at.is_none() && key.expired_at.is_none_or(|date| date > now),
            "expiring" => {
                key.deleted_at.is_none()
                    && key
                        .expired_at
                        .is_some_and(|date| date > now && date <= expiring_by)
            }
            "expired" => key.deleted_at.is_none() && key.expired_at.is_some_and(|date| date <= now),
            "revoked" => key.deleted_at.is_some(),
            _ => !state.hide_revoked || key.deleted_at.is_none(),
        })
        .collect();

    if status == "expiring" {
        keys.sort_unstable_by_key(|key| (key.expired_at, key.id));
    } else {
        keys.sort_unstable_by_key(|key| Reverse((key.created_at, key.id)));
    }

    let page = page.max(1);
    let offset = usize::try_from(i64::from(page - 1) * i64::from(PAGE_SIZE)).unwrap_or(usize::MAX);
    let total = keys.len() as i64;
    Ok(KeyListResponse {
        keys: keys
            .into_iter()
            .skip(offset)
            .take(PAGE_SIZE as usize)
            .collect(),
        total,
        hide_revoked: state.hide_revoked,
        page,
        per_page: PAGE_SIZE,
    })
}

pub async fn list_key_subscriptions() -> Result<Vec<(String, String)>, ServerFnError> {
    let state = load();
    let mut subscriptions: BTreeMap<_, _> = state
        .plans
        .into_iter()
        .map(|plan| (plan.name, plan.display_name))
        .collect();
    for name in state.keys.into_iter().filter_map(|key| key.subscription) {
        if !name.is_empty() {
            subscriptions.entry(name.clone()).or_insert(name);
        }
    }
    let mut subscriptions: Vec<_> = subscriptions.into_iter().collect();
    subscriptions.sort_by(|(name_a, display_a), (name_b, display_b)| {
        (display_a, name_a).cmp(&(display_b, name_b))
    });
    Ok(subscriptions)
}

pub async fn create_key(req: CreateKeyRequest) -> Result<AuthenticationKey, ServerFnError> {
    let mut state = load();
    let plan = req
        .subscription_type_id
        .map(|id| find_plan(&state, id))
        .transpose()?;
    let rate_limit = req
        .rate_limit_daily
        .or_else(|| plan.map(|plan| plan.rate_limit_amount))
        .unwrap_or(6_000.0);
    validate_amount(rate_limit)?;
    let id = next_id(state.keys.iter().map(|key| key.id))?;
    let now = Utc::now();
    let key = AuthenticationKey {
        id,
        key: format!("mock_preview_key_{id:08x}"),
        device_id: validate_device(req.device_id)?,
        last_auth_version: None,
        v3_installation_id: None,
        v3_previously_enrolled: false,
        subscription: plan.map(|plan| plan.name.clone()).or(req.subscription),
        rate_limit_daily: rate_limit,
        rate_limit_remaining: rate_limit,
        rate_limit_updated_at: None,
        username: req.username,
        email: req.email,
        created_by: Some(ADMIN.into()),
        updated_by: None,
        deleted_by: None,
        created_at: now,
        updated_at: now,
        expired_at: parse_expiration(req.expired_at.as_deref())?,
        deleted_at: None,
        subscription_type_id: req.subscription_type_id,
        rate_limit_interval_id: plan.map(|plan| plan.rate_limit_interval_id),
    };
    state.keys.push(key.clone());
    state.record("KeyIssued", &key);
    save(&state)?;
    Ok(key)
}

pub async fn update_key(
    id: i32,
    req: UpdateKeyRequest,
) -> Result<AuthenticationKey, ServerFnError> {
    let mut state = load();
    let plan = req
        .subscription_type_id
        .map(|id| find_plan(&state, id))
        .transpose()?;
    let subscription = plan.map(|plan| plan.name.clone()).or(req.subscription);
    let interval_id = plan.map(|plan| plan.rate_limit_interval_id);
    let key = find_key(&mut state, id)?;

    if let Some(device) = req.device_id {
        let device = validate_device(device)?;
        if key.device_id != device {
            key.device_id = device;
            key.v3_installation_id = None;
        }
    }
    if req.clear_username || req.username.is_some() {
        key.username = req.username.filter(|_| !req.clear_username);
    }
    if req.clear_email || req.email.is_some() {
        key.email = req.email.filter(|_| !req.clear_email);
    }
    if let Some(rate_limit) = req.rate_limit_daily {
        validate_amount(rate_limit)?;
        key.rate_limit_daily = rate_limit;
    }
    key.subscription = subscription.or(key.subscription.take());
    key.subscription_type_id = req.subscription_type_id.or(key.subscription_type_id);
    key.rate_limit_interval_id = interval_id.or(key.rate_limit_interval_id);
    key.expired_at = parse_expiration(req.expired_at.as_deref())?;
    key.updated_at = Utc::now();
    key.updated_by = Some(ADMIN.into());

    let key = key.clone();
    state.record("KeyUpdated", &key);
    save(&state)?;
    Ok(key)
}

pub async fn revoke_key(id: i32) -> Result<(), ServerFnError> {
    change_key(id, "KeyRevoked", |key, now| {
        if key.deleted_at.is_some() {
            return false;
        }
        key.deleted_at = Some(now);
        key.deleted_by = Some(ADMIN.into());
        true
    })
}

pub async fn unrevoke_key(id: i32) -> Result<(), ServerFnError> {
    change_key(id, "KeyUnrevoked", |key, _| {
        if key.deleted_at.take().is_none() {
            return false;
        }
        key.deleted_by = None;
        true
    })
}

pub async fn reset_device(
    id: i32,
    expected_device_id: String,
    expected_installation_id: Option<String>,
) -> Result<(), ServerFnError> {
    let mut state = load();
    let key = find_key(&mut state, id)?;
    if key.device_id != expected_device_id || key.v3_installation_id != expected_installation_id {
        return Err(ServerFnError::new(
            "Device bindings changed. Check the refreshed row before trying again.",
        ));
    }
    key.device_id = DeviceId::unclaimed().into_inner();
    key.v3_installation_id = None;
    key.updated_at = Utc::now();
    key.updated_by = Some(ADMIN.into());
    let key = key.clone();
    state.record("DeviceBindingsReset", &key);
    save(&state)
}

pub async fn reset_rate_limit(id: i32) -> Result<(), ServerFnError> {
    change_key(id, "RateLimitReset", |key, now| {
        key.rate_limit_remaining = key.rate_limit_daily;
        key.rate_limit_updated_at = Some(now);
        true
    })
}

fn change_key(
    id: i32,
    action: &str,
    change: impl FnOnce(&mut AuthenticationKey, DateTime<Utc>) -> bool,
) -> Result<(), ServerFnError> {
    let mut state = load();
    let key = find_key(&mut state, id)?;
    let now = Utc::now();
    if !change(key, now) {
        return Ok(());
    }
    key.updated_at = now;
    key.updated_by = Some(ADMIN.into());
    let key = key.clone();
    state.record(action, &key);
    save(&state)
}

pub async fn list_subscription_types() -> Result<Vec<SubscriptionType>, ServerFnError> {
    let mut plans = list_all_subscription_types().await?;
    plans.retain(|plan| plan.is_active);
    Ok(plans)
}

pub async fn list_all_subscription_types() -> Result<Vec<SubscriptionType>, ServerFnError> {
    let mut plans = load().plans;
    plans.sort_by(|a, b| {
        a.rate_limit_amount
            .total_cmp(&b.rate_limit_amount)
            .then(a.id.cmp(&b.id))
    });
    Ok(plans)
}

pub async fn create_subscription_type(
    req: CreateSubscriptionTypeRequest,
) -> Result<SubscriptionType, ServerFnError> {
    let mut state = load();
    let now = Utc::now();
    let plan = SubscriptionType {
        id: next_id(state.plans.iter().map(|plan| plan.id))?,
        name: req.name.trim().into(),
        display_name: req.display_name.trim().into(),
        rate_limit_amount: req.rate_limit_amount,
        rate_limit_interval_id: req.rate_limit_interval_id,
        is_active: true,
        created_at: now,
        updated_at: now,
    };
    validate_plan(&state, &plan)?;
    state.plans.push(plan.clone());
    save(&state)?;
    Ok(plan)
}

pub async fn update_subscription_type(
    id: i32,
    req: UpdateSubscriptionTypeRequest,
) -> Result<SubscriptionType, ServerFnError> {
    let mut state = load();
    let index = state
        .plans
        .iter()
        .position(|plan| plan.id == id)
        .ok_or_else(|| ServerFnError::new("Subscription type was not found."))?;
    let mut plan = state.plans[index].clone();
    if let Some(name) = req.name {
        plan.name = name.trim().into();
    }
    if let Some(display_name) = req.display_name {
        plan.display_name = display_name.trim().into();
    }
    plan.rate_limit_amount = req.rate_limit_amount.unwrap_or(plan.rate_limit_amount);
    plan.rate_limit_interval_id = req
        .rate_limit_interval_id
        .unwrap_or(plan.rate_limit_interval_id);
    plan.is_active = req.is_active.unwrap_or(plan.is_active);
    plan.updated_at = Utc::now();
    validate_plan(&state, &plan)?;
    state.plans[index] = plan.clone();
    save(&state)?;
    Ok(plan)
}

pub async fn delete_subscription_type(id: i32) -> Result<(), ServerFnError> {
    let mut state = load();
    if state
        .keys
        .iter()
        .any(|key| key.subscription_type_id == Some(id))
    {
        return Err(ServerFnError::new(
            "This subscription type is in use by API keys. Deactivate it instead.",
        ));
    }
    state.plans.retain(|plan| plan.id != id);
    save(&state)
}

pub async fn list_all_rate_limit_intervals() -> Result<Vec<RateLimitInterval>, ServerFnError> {
    let mut intervals = load().intervals;
    intervals.sort_unstable_by_key(|interval| (interval.duration_seconds, interval.id));
    Ok(intervals)
}

pub async fn create_rate_limit_interval(
    req: CreateRateLimitIntervalRequest,
) -> Result<RateLimitInterval, ServerFnError> {
    let mut state = load();
    let now = Utc::now();
    let interval = RateLimitInterval {
        id: next_id(state.intervals.iter().map(|interval| interval.id))?,
        name: req.name.trim().into(),
        display_name: req.display_name.trim().into(),
        duration_seconds: req.duration_seconds,
        is_active: true,
        created_at: now,
        updated_at: now,
    };
    validate_interval(&state, &interval)?;
    state.intervals.push(interval.clone());
    save(&state)?;
    Ok(interval)
}

pub async fn update_rate_limit_interval(
    id: i32,
    req: UpdateRateLimitIntervalRequest,
) -> Result<RateLimitInterval, ServerFnError> {
    let mut state = load();
    let index = state
        .intervals
        .iter()
        .position(|interval| interval.id == id)
        .ok_or_else(|| ServerFnError::new("Rate limit interval was not found."))?;
    let mut interval = state.intervals[index].clone();
    if let Some(name) = req.name {
        interval.name = name.trim().into();
    }
    if let Some(display_name) = req.display_name {
        interval.display_name = display_name.trim().into();
    }
    interval.duration_seconds = req.duration_seconds.unwrap_or(interval.duration_seconds);
    interval.is_active = req.is_active.unwrap_or(interval.is_active);
    interval.updated_at = Utc::now();
    validate_interval(&state, &interval)?;
    state.intervals[index] = interval.clone();
    save(&state)?;
    Ok(interval)
}

pub async fn delete_rate_limit_interval(id: i32) -> Result<(), ServerFnError> {
    let mut state = load();
    if state
        .plans
        .iter()
        .any(|plan| plan.rate_limit_interval_id == id)
        || state
            .keys
            .iter()
            .any(|key| key.rate_limit_interval_id == Some(id))
    {
        return Err(ServerFnError::new(
            "This interval is in use by subscription types or API keys. Deactivate it instead.",
        ));
    }
    state.intervals.retain(|interval| interval.id != id);
    save(&state)
}

fn find_plan(state: &State, id: i32) -> Result<&SubscriptionType, ServerFnError> {
    state
        .plans
        .iter()
        .find(|plan| plan.id == id)
        .ok_or_else(|| ServerFnError::new("Subscription type was not found."))
}

fn find_key(state: &mut State, id: i32) -> Result<&mut AuthenticationKey, ServerFnError> {
    state
        .keys
        .iter_mut()
        .find(|key| key.id == id)
        .ok_or_else(|| ServerFnError::new("API key was not found."))
}

fn next_id(ids: impl Iterator<Item = i32>) -> Result<i32, ServerFnError> {
    ids.max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| ServerFnError::new("No more record IDs are available."))
}

fn validate_device(device: String) -> Result<String, ServerFnError> {
    DeviceId::parse(device.trim())
        .map(DeviceId::into_inner)
        .map_err(|error| ServerFnError::new(error.to_string()))
}

fn validate_amount(amount: f64) -> Result<(), ServerFnError> {
    RateLimitAmount::new(amount)
        .map(|_| ())
        .map_err(|error| ServerFnError::new(error.to_string()))
}

fn validate_plan(state: &State, plan: &SubscriptionType) -> Result<(), ServerFnError> {
    validate_names(&plan.name, &plan.display_name, 100)?;
    validate_amount(plan.rate_limit_amount)?;
    if state
        .plans
        .iter()
        .any(|other| other.id != plan.id && other.name == plan.name)
    {
        return Err(ServerFnError::new(
            "A subscription type with this name already exists.",
        ));
    }
    if !state
        .intervals
        .iter()
        .any(|interval| interval.id == plan.rate_limit_interval_id)
    {
        return Err(ServerFnError::new(
            "Choose an existing rate limit interval.",
        ));
    }
    Ok(())
}

fn validate_interval(state: &State, interval: &RateLimitInterval) -> Result<(), ServerFnError> {
    validate_names(&interval.name, &interval.display_name, 50)?;
    RateLimitWindow::from_seconds(interval.duration_seconds)
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    if state
        .intervals
        .iter()
        .any(|other| other.id != interval.id && other.name == interval.name)
    {
        return Err(ServerFnError::new(
            "An interval with this name already exists.",
        ));
    }
    Ok(())
}

fn validate_names(
    name: &str,
    display_name: &str,
    max_name_length: usize,
) -> Result<(), ServerFnError> {
    if name.is_empty() || name.chars().count() > max_name_length {
        return Err(ServerFnError::new(format!(
            "Enter a name of 1 to {max_name_length} characters."
        )));
    }
    if display_name.is_empty() || display_name.chars().count() > 100 {
        return Err(ServerFnError::new(
            "Enter a display name of 1 to 100 characters.",
        ));
    }
    Ok(())
}

fn parse_expiration(value: Option<&str>) -> Result<Option<DateTime<Utc>>, ServerFnError> {
    value
        .filter(|value| !value.is_empty())
        .map(|value| {
            DateTime::parse_from_rfc3339(value)
                .map(|date| date.with_timezone(&Utc))
                .or_else(|_| {
                    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M")
                        .map(|date| date.and_utc())
                })
                .map_err(|_| ServerFnError::new("Enter a valid expiration date."))
        })
        .transpose()
}
