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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PERMISSION: &str = "eaglerx-pumpkin:command.notify";
const NOTIFY_RATE_LIMIT: u32 = 10; // max notifications per operator per minute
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
    for (name, dismiss) in [("eaglernotify", false), ("eaglernotifyhide", true)] {
        let command = Command::new(
            &[name.into()],
            "Control an Eagler badge: <username|*> <JSON>",
        );
        let make_json = |broadcast| {
            CommandNode::argument("notification", &ArgumentType::String(StringType::Greedy))
                .execute(make_handler(
                    Arc::clone(&runtime),
                    dismiss,
                    broadcast,
                ))
        };
        let broadcast = CommandNode::literal("*").then(make_json(true));
        let target = CommandNode::argument("target", &ArgumentType::String(StringType::SingleWord))
            .then(make_json(false));
        context.register_command(command.then(broadcast).then(target), PERMISSION);
    }

    Ok(())
}

/// Per-operator notification rate limiter. Tracks the count of recent sends
/// and an approximate expiration for the oldest slot, pruned periodically.
struct NotifyRate {
    limit: u32,
    slots: Vec<Instant>,
}

impl NotifyRate {
    fn new(limit: u32) -> Self {
        Self { limit, slots: Vec::new() }
    }

    /// Returns true if the send is allowed, false if rate-limited.
    fn allow(&mut self, now: Instant) -> bool {
        // Drop expired slots.
        while self.slots.first().is_some_and(|&t| now.duration_since(t) >= NOTIFY_RATE_WINDOW) {
            self.slots.remove(0);
        }
        if self.slots.len() >= self.limit as usize {
            return false;
        }
        self.slots.push(now);
        true
    }
}

struct Handler {
    broadcast: bool,
    dismiss: bool,
    runtime: Arc<Mutex<Option<Runtime>>>,
    rate_limit: Arc<Mutex<Option<NotifyRate>>>,
}

fn make_handler(
    runtime: Arc<Mutex<Option<Runtime>>>,
    dismiss: bool,
    broadcast: bool,
) -> Handler {
    Handler {
        runtime,
        dismiss,
        broadcast,
        rate_limit: Arc::new(Mutex::new(Some(NotifyRate::new(NOTIFY_RATE_LIMIT)))),
    }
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
        // Check per-operator rate limit before processing.
        {
            let mut rate = self
                .rate_limit
                .lock()
                .map_err(|_| failure("Gateway lock unavailable"))?;
            let rate = rate.as_mut().ok_or_else(|| failure("rate limiter unavailable"))?;
            if !rate.allow(Instant::now()) {
                return Err(failure(
                    "Notification command rate-limited (max 10 per minute)",
                ));
            }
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
            match &request {
                Request::Show(request) => runtime.notify(&target, request),
                Request::Hide(request) => runtime.dismiss_notification(&target, request),
            }
            .map_err(|e| failure(&e))?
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
