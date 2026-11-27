//! Apply new gateway settings from the plugin data directory.
use crate::{config::Config, runtime::Runtime};
use pumpkin_plugin_api::{
    Server,
    command::{CommandError, CommandNode, CommandSender, ConsumedArgs},
    commands::CommandHandler,
    text::TextComponent,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub const PERMISSION: &str = "eaglerx-pumpkin:command.reload";

pub fn node(runtime: Arc<Mutex<Option<Runtime>>>, path: PathBuf) -> CommandNode {
    CommandNode::literal("reload").execute(Handler { runtime, path })
}

struct Handler {
    runtime: Arc<Mutex<Option<Runtime>>>,
    path: PathBuf,
}

impl CommandHandler for Handler {
    fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !sender.has_permission(&server, PERMISSION) {
            return Err(CommandError::PermissionDenied);
        }

        let failure = |error: String| {
            CommandError::CommandFailed(TextComponent::text(&format!("Reload failed: {error}")))
        };
        let config = Config::load(&self.path).map_err(failure)?;
        {
            let mut guard = self
                .runtime
                .lock()
                .map_err(|_| failure("Gateway lock unavailable".into()))?;
            let runtime = guard
                .as_mut()
                .ok_or_else(|| failure("Gateway is unloaded".into()))?;
            runtime
                .reload(config)
                .map_err(|error| failure(error.to_string()))?;
        }
        tracing::info!("EaglerXPumpkin reloaded from {:?}", self.path);
        sender.send_message(TextComponent::text(
            "Gateway configuration reloaded. Connected clients need to reconnect.",
        ));
        Ok(1)
    }
}
