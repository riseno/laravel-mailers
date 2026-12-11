//! `mailers:prune`, which the provider schedules daily.

use laravel::console::{Console, clap};
use laravel::time::ToSpan;

use crate::MailersConfig;
use crate::models::webhook_event;

/// Delete processed webhook events received more than `MAILERS_WEBHOOK_RETENTION_DAYS` ago.
///
/// ```shell
/// laravel mailers:prune
/// ```
#[derive(clap::Parser)]
#[command(name = "mailers:prune")]
pub(crate) struct Prune;

#[laravel::console::command]
impl Prune {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let days = laravel::config()
            .section::<MailersConfig>()
            .webhook_retention_days;
        let before = laravel::now()
            .checked_sub(i64::from(days).days())?
            .timestamp();
        let pruned = webhook_event::prune(before).await?;

        console.info(format!("Pruned {pruned} processed mail webhook events."));
        Ok(())
    }
}
