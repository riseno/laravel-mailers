use laravel::db::Transaction;

/// Each mail webhook event, stored once under `{service}:{event_id}`.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("mailers_webhook_events", |table| {
            table.string("id").primary();
            table.string("service").length(20);
            table.string("event").length(20);
            table.long_text("activity");
            table.timestamp("received_at");
            table.timestamp("processed_at").nullable();
            table.text("last_error").nullable();
            table.index(["processed_at", "received_at"]);
        })
        .await
}
