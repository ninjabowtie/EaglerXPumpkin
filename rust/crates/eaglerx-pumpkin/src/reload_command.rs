//! Pumpkin command: "/eaglerxpumpkin reload" — reads the latest config,
//! stops the current gateway, and starts a fresh listener.
use crate::{config::Config, runtime::Runtime};
use pumpkin_plugin_api::{
    Context, Server,
    command::{Command, CommandError, CommandNode, CommandSender, ConsumedArgs},
    commands::CommandHandler,
    permission::{Permission, PermissionDefault, PermissionLevel},
    text::TextComponent,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const PERMISSION: &str = "eaglerx-pumpkin:command.reload";

pub fn register(
    context: &Context,
    runtime: Arc<Mutex<Option<Runtime>>>,
) -> Result<(), String> {
    // Register permission idempotently.
    if let Err(e) = context.register_permission(&Permission {
        node: PERMISSION.into(),
        description: "Reload EaglerXPumpkin configuration".into(),
        default: PermissionDefault::Op(PermissionLevel::Two),
        children: vec![],
    }) && !e.to_lowercase().contains("already registered")
    {
        return Err(format!("permission registration failed: {e}"));
    }

    // Store data_folder on the handler so it knows where to find eagler.toml.
    let data_folder = context.get_data_folder().to_string();

    let reload_node = CommandNode::literal("reload".into()).execute(Handler {
        runtime: Arc::clone(&runtime),
        data_folder,
    });

    let command = Command::new(
        &["eaglerxpumpkin".to_string()],
        "Reload EaglerXPumpkin configuration",
    );
    context.register_command(command.then(reload_node), PERMISSION);

    Ok(())
}

/// Handler that reloads the server by rereading config and restarting the
/// listener in-place.
struct Handler {
    runtime: Arc<Mutex<Option<Runtime>>>,
    data_folder: String,
}

impl Clone for Handler {
    fn clone(&self) -> Self {
        Self {
            runtime: Arc::clone(&self.runtime),
            data_folder: self.data_folder.clone(),
        }
    }
}

impl CommandHandler for Handler {
    fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        _args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !sender.has_permission(&_server, PERMISSION) {
            return Err(CommandError::PermissionDenied);
        }

        if let Err(e) = reload(&self.runtime, &self.data_folder) {
            sender.send_message(TextComponent::text(&format!(
                "  [ERROR] Reload failed: {e}"
            )));
            return Err(CommandError::CommandFailed(TextComponent::text(&e)));
        }

        sender.send_message(TextComponent::text(
            "  [OK] Reloaded. New config is now active.",
        ));
        Ok(1)
    }
}

/// Reloads the gateway by reading the (possibly updated) eagler.toml, stopping
/// the current listener, and binding a fresh one in-place.
///
/// All existing TCP/WebSocket connections are forcibly closed during the
/// listener swap — clients will need to reconnect.  This is intentional: an
/// admin explicitly requesting a reload understands the cost.
pub fn reload(
    runtime: &Arc<Mutex<Option<Runtime>>>,
    data_folder: &str,
) -> Result<(), String> {
    // Read the (possibly recently-changed) config file.
    let path = PathBuf::from(data_folder).join("eagler.toml");
    let new_config = Config::load(&path)?;

    // Replace the runtime in-place.  The scheduler task still holds this
    // Arc, so after this call the next poll() invocation will drive the
    // new listener automatically.  Existing clients are dropped.
    match runtime.lock() {
        Ok(mut guard) => {
            guard.replace(
                Runtime::bind(new_config).map_err(|e| format!("listener failed: {e}"))?,
            );
            tracing::info!("EaglerXPumpkin reloaded from {path:?}");
            Ok(())
        }
        Err(e) => Err(format!("Runtime lock unavailable during reload: {e}")),
    }
}
