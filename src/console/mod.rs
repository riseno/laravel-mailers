//! `mailers:prune`, which the provider schedules daily.

use laravel::console::{Console, clap};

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
        let before = laravel::config()
            .section::<MailersConfig>()
            .retained_since()?;
        let pruned = webhook_event::prune(before).await?;

        console.info(format!("Pruned {pruned} processed mail webhook events."));
        Ok(())
    }
}
