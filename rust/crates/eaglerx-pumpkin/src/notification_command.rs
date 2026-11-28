//! Pumpkin command adapter. Host permission checks happen before dispatch;
//! recheck the same permission before touching gateway state.
use crate::{
    notifications::{DEFAULT_BADGE_ID, DismissNotification, Notification, validate_target},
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
        let (usage, argument) = if dismiss {
            ("Hide an Eagler badge: <players> [badge ID]", "badge_id")
        } else {
            ("Show an Eagler badge: <players> <message>", "message")
        };
        let handler = || Handler {
            runtime: Arc::clone(&runtime),
            dismiss,
            argument,
            sends: Arc::clone(&sends),
        };
        let target = CommandNode::argument("target", &ArgumentType::Players);
        let target = if dismiss {
            target.execute(handler())
        } else {
            target
        };
        let command = Command::new(&[name.into()], usage).then(
            target.then(
                CommandNode::argument(argument, &ArgumentType::String(StringType::Greedy))
                    .execute(handler()),
            ),
        );
        context.register_command(command, PERMISSION);
    }

    Ok(())
}

struct Handler {
    dismiss: bool,
    argument: &'static str,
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
        let Arg::Players(players) = args.get_value("target") else {
            return Err(failure("Expected a player name or selector"));
        };
        let targets: Vec<_> = players
            .iter()
            .map(|player| player.get_name())
            .filter(|name| name != "*" && validate_target(name).is_ok())
            .collect();
        let input = match args.get_value(self.argument) {
            Arg::Simple(input) => input,
            _ => String::new(),
        };
        let input = input.trim();
        let request = Request::parse(input, self.dismiss).map_err(|e| failure(&e))?;
        // Release the locks before sending host feedback.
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
            let queued = targets
                .iter()
                .try_fold(0, |queued, target| {
                    match &request {
                        Request::Show(request) => runtime.notify(target, request),
                        Request::Hide(request) => runtime.dismiss_notification(target, request),
                    }
                    .map(|count| queued + count)
                })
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

impl Request {
    fn parse(input: &str, dismiss: bool) -> Result<Self, String> {
        if dismiss {
            let request = if input.starts_with('{') {
                DismissNotification::from_json(input)?
            } else {
                let id = if input.is_empty() {
                    DEFAULT_BADGE_ID
                } else {
                    input
                };
                crate::notifications::validate_id(id)?;
                DismissNotification { id: id.into() }
            };
            return Ok(Self::Hide(request));
        }
        let request = if input.starts_with('{') {
            Notification::from_json(input)?
        } else {
            let request = Notification {
                body: input.into(),
                ..Notification::default()
            };
            request.validate()?;
            request
        };
        Ok(Self::Show(request))
    }
}
