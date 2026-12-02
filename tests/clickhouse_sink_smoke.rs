//! ClickHouse sink smoke test.
//!
//! Requires a live ClickHouse instance. Run with:
//!   CLICKHOUSE_URL=http://user:pass@host:8123/db \
//!   cargo test --features ssr clickhouse_sink -- --ignored

#[cfg(feature = "ssr")]
mod tests {
    use chrono::Utc;
    use koentji::domain::authentication::auth_event::{AuthEvent, AuthEventDecision};
    use koentji::domain::authentication::auth_event_sink::AuthEventSink;
    use koentji::infrastructure::clickhouse::auth_event_sink::ClickHouseAuthEventSink;

    fn make_event(auth_key_id: i64) -> AuthEvent {
        AuthEvent {
            occurred_at: Utc::now(),
            auth_key_id,
            usage: 1.0,
            remaining_after: 9.0,
            decision: AuthEventDecision::Allowed,
            denial_reason: None,
            latency_us: 42,
        }
    }

    #[tokio::test]
    #[ignore = "requires CLICKHOUSE_URL — run with: cargo test --features ssr clickhouse_sink -- --ignored"]
    async fn sink_records_events_to_clickhouse() {
        std::env::var("CLICKHOUSE_URL")
            .expect("CLICKHOUSE_URL must identify a disposable ClickHouse database");
        // Use the application's URL parser so credentials and database selection
        // match the server instead of silently querying as the default user.
        let client = koentji::clickhouse_db::create_client().await;
        let sink = ClickHouseAuthEventSink::spawn(client.clone());

        // Synthetic opaque ID per run; no fixture credential enters the sink.
        let test_id = Utc::now().timestamp_micros();

        for _ in 0..10 {
            sink.record(make_event(test_id));
        }

        // Wait for the batch (1-second timeout) to flush.
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;

        let count: u64 = client
            .query("SELECT count() FROM auth_events WHERE auth_key_id = ? AND auth_key = ? AND device_id = ?")
            .bind(test_id)
            .bind(format!("key:{test_id}"))
            .bind(format!("device:{test_id}"))
            .fetch_one()
            .await
            .expect("count query failed");

        assert_eq!(count, 10, "expected 10 rows, got {count}");
    }
}
