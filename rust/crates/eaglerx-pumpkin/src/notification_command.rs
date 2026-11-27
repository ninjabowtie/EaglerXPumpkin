//! Pumpkin command adapter. Host permission checks happen before dispatch;
//! recheck the same permission before touching gateway state.
use crate::{
    notifications::{DismissNotification, Notification},
    runtime::Runtime,
};
use pumpkin_plugin_api::{
    Context, Server,
    command::{
        Arg, ArgumentType, Command, CommandError, CommandNode, CommandSender, ConsumedArgs,
        StringType,
    },
    commands::CommandHandler,
    permission::{Permission, PermissionDefault, PermissionLevel},
    text::TextComponent,
};
use std::time::{Duration, Instant};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const PERMISSION: &str = "eaglerx-pumpkin:command.notify";
const NOTIFY_RATE_LIMIT: usize = 10;
const NOTIFY_RATE_WINDOW: Duration = Duration::from_secs(60);

pub fn register(context: &Context, runtime: Arc<Mutex<Option<Runtime>>>) -> Result<(), String> {
    // Register the permission idempotently: if it is already registered from a
    // previous load (plugin reload), ignore the error and proceed.  The host
    // does not provide an explicit update or unregister API, so silently
    // swallowing "already registered" is the only safe strategy.
    if let Err(e) = context.register_permission(&Permission {
        node: PERMISSION.into(),
        description: "Send dynamic notification badges to Eagler clients".into(),
        default: PermissionDefault::Op(PermissionLevel::Two),
        children: vec![],
    }) && !e.to_lowercase().contains("already registered")
    {
        return Err(format!("permission registration failed: {e}"));
    }
    let sends = Arc::new(Mutex::new(VecDeque::new()));
    for (name, dismiss) in [("eaglernotify", false), ("eaglernotifyhide", true)] {
        let command = Command::new(
            &[name.into()],
            "Control an Eagler badge: <username|*> <JSON>",
        );
        let make_json = |broadcast| {
            CommandNode::argument("notification", &ArgumentType::String(StringType::Greedy))
                .execute(Handler {
                    runtime: Arc::clone(&runtime),
                    dismiss,
                    broadcast,
                    sends: Arc::clone(&sends),
                })
        };
        let broadcast = CommandNode::literal("*").then(make_json(true));
        let target = CommandNode::argument("target", &ArgumentType::String(StringType::SingleWord))
            .then(make_json(false));
        context.register_command(command.then(broadcast).then(target), PERMISSION);
    }

    Ok(())
}

struct Handler {
    broadcast: bool,
    dismiss: bool,
    runtime: Arc<Mutex<Option<Runtime>>>,
    sends: Arc<Mutex<VecDeque<Instant>>>,
}

fn failure(message: &str) -> CommandError {
    CommandError::CommandFailed(TextComponent::text(message))
}

impl CommandHandler for Handler {
    fn handle(
        &self,
        sender: CommandSender,
        server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !sender.has_permission(&server, PERMISSION) {
            return Err(CommandError::PermissionDenied);
        }
        let target = if self.broadcast {
            "*".into()
        } else if let Arg::Simple(target) = args.get_value("target") {
            target
        } else {
            return Err(failure("Expected username or *"));
        };
        let Arg::Simple(json) = args.get_value("notification") else {
            return Err(failure("Expected notification JSON"));
        };
        let request = if self.dismiss {
            Request::Hide(DismissNotification::from_json(&json).map_err(|e| failure(&e))?)
        } else {
            Request::Show(Notification::from_json(&json).map_err(|e| failure(&e))?)
        };
        // Release the lock before invoking host feedback APIs.
        let queued = {
            let mut runtime = self
                .runtime
                .lock()
                .map_err(|_| failure("Gateway lock unavailable"))?;
            let runtime = runtime
                .as_mut()
                .ok_or_else(|| failure("Gateway is unloaded"))?;
            if !runtime.config().dynamic_notifications {
                return Err(failure("Dynamic notifications are disabled"));
            }
            let mut sends = self
                .sends
                .lock()
                .map_err(|_| failure("Rate limiter unavailable"))?;
            let now = Instant::now();
            while sends
                .front()
                .is_some_and(|sent| now.duration_since(*sent) >= NOTIFY_RATE_WINDOW)
            {
                sends.pop_front();
            }
            if sends.len() >= NOTIFY_RATE_LIMIT {
                return Err(failure(
                    "Notification commands are limited to 10 actions per minute",
                ));
            }
            let queued = match &request {
                Request::Show(request) => runtime.notify(&target, request),
                Request::Hide(request) => runtime.dismiss_notification(&target, request),
            }
            .map_err(|e| failure(&e))?;
            sends.push_back(now);
            queued
        };
        sender.send_message(TextComponent::text(&format!(
            "Badge action queued for {queued} Eagler connection(s)"
        )));
        Ok(queued as i32)
    }
}

enum Request {
    Show(Notification),
    Hide(DismissNotification),
}
