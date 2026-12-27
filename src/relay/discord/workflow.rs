//! Only a fresh, acknowledged owner interaction reaches the workflow dispatcher.

use super::{Snowflake, intake::Intake};
use crate::config::Language;
use crate::host::{Runtime, Workflow};

impl<T: Runtime> Intake<T> {
    pub(super) async fn dispatch_workflow(
        &self,
        channel: Snowflake,
        id: Snowflake,
        workflow: Workflow,
        task: &str,
    ) -> String {
        let thread = self.watches_command_room(channel, true);
        let name = workflow.name();
        let reply = match self
            .lanes
            .discord_workflow(channel, id, thread, workflow, task)
            .await
        {
            Ok(receipt) => format!("/{name} · {receipt}"),
            Err(reason) => match self.language {
                Language::Korean => format!("/{name} 실행을 확인하지 못했습니다. {reason}"),
                Language::English => format!("/{name} was not confirmed: {reason}"),
            },
        };
        reply.chars().take(1900).collect()
    }
}
