use laravel::db::Transaction;

/// What the tests' listeners saw: one row each time a Laravel event reached one.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("processed_events", |table| {
            table.id();
            table.string("event");
            table.string("event_id");
            table.integer("server");
            table.long_text("data");
        })
        .await
}
