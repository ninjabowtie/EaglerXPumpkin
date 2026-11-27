//! Report gateway status without running the network poller.
use crate::runtime::Runtime;
use pumpkin_plugin_api::{
    Server,
    command::{CommandError, CommandNode, CommandSender, ConsumedArgs},
    commands::CommandHandler,
    text::TextComponent,
};
use std::fmt::Write;
use std::sync::{Arc, Mutex};

pub const PERMISSION: &str = "eaglerx-pumpkin:command.info";

pub fn node(runtime: Arc<Mutex<Option<Runtime>>>) -> CommandNode {
    let handler = |report| Handler {
        runtime: Arc::clone(&runtime),
        report,
    };
    CommandNode::literal("info")
        .execute(handler(overview))
        .then(CommandNode::literal("stats").execute(handler(stats)))
        .then(CommandNode::literal("config").execute(handler(config)))
}

struct Handler {
    runtime: Arc<Mutex<Option<Runtime>>>,
    report: fn(&Runtime) -> String,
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

        let report = {
            let guard = self.runtime.lock().map_err(|_| {
                CommandError::CommandFailed(TextComponent::text("Gateway lock unavailable"))
            })?;
            let runtime = guard.as_ref().ok_or_else(|| {
                CommandError::CommandFailed(TextComponent::text("Gateway is unloaded"))
            })?;
            (self.report)(runtime)
        };
        sender.send_message(TextComponent::text(&report));
        Ok(1)
    }
}

fn overview(runtime: &Runtime) -> String {
    let cfg = runtime.config();
    let address = runtime
        .local_addr()
        .map_or_else(|_| "unavailable".into(), |addr| addr.to_string());
    let (min, max) = cfg.minecraft_protocol_range();
    format!(
        "EaglerXPumpkin {}\nListening: {address}\nBackend: {}\nMinecraft protocol: {} (range {min}–{max})\n{}",
        env!("CARGO_PKG_VERSION"),
        cfg.backend_addr(),
        cfg.minecraft_protocol,
        stats(runtime)
    )
}

fn stats(runtime: &Runtime) -> String {
    let mut report = format!(
        "Connections: {}/{} (peak {})\nPlaying Eagler sessions: {} (peak {})\nQueued: {} bytes\nAccepted: {} | Closed: {} | Refused: {} | Filtered: {} | Rate-limited: {}",
        runtime.connection_count(),
        runtime.config().max_connections,
        runtime.peak_connections(),
        runtime.playing_count(),
        runtime.peak_playing(),
        runtime.total_queued_bytes(),
        runtime.accepted(),
        runtime.closed(),
        runtime.refused(),
        runtime.filtered(),
        runtime.rate_limited(),
    );
    let players = runtime.active_players();
    if !players.is_empty() {
        let _ = write!(report, "\nActive Eagler players: {}", players.join(", "));
    }
    report
}

fn config(runtime: &Runtime) -> String {
    let cfg = runtime.config();
    let (min, max) = cfg.minecraft_protocol_range();
    let memory = cfg
        .max_memory_bytes
        .map_or_else(|| "unlimited".into(), |bytes| bytes.to_string());
    let icon = if cfg.motd_icon.is_some() {
        "custom"
    } else {
        "built-in"
    };
    let mut report = format!(
        "Loaded configuration\nlisten_address: {}\nlisten_port: {}\nbackend_address: {}\nbackend_port: {}\nserver_address: {}\nminecraft_protocol: {} (range {min}–{max})\nmax_connections: {}\nhandshake_timeout_secs: {}\nidle_timeout_secs: {}\nconnections_per_minute: {}\ndiagnostics_interval_secs: {}\nmax_memory_bytes: {memory}\nip_allowlist: {} entries\nip_blocklist: {} entries\ndynamic_notifications: {}\nmotd: {}\nmotd_icon: {icon}\nmotd_frames: {}\nmotd_interval_ms: {}\nmotd_close_after_ms: {}",
        cfg.listen_address,
        cfg.listen_port,
        cfg.backend_address,
        cfg.backend_port,
        cfg.server_address,
        cfg.minecraft_protocol,
        cfg.max_connections,
        cfg.handshake_timeout_secs,
        cfg.idle_timeout_secs,
        cfg.connections_per_minute,
        cfg.diagnostics_interval_secs,
        cfg.ip_allowlist.len(),
        cfg.ip_blocklist.len(),
        cfg.dynamic_notifications,
        cfg.motd,
        cfg.motd_frames.len(),
        cfg.motd_interval_ms,
        cfg.motd_close_after_ms,
    );
    if !cfg.pause_menu_button.is_empty() {
        let _ = write!(
            report,
            "\npause_menu_button: {}\npause_menu_url: {}",
            cfg.pause_menu_button, cfg.pause_menu_url
        );
    }
    report
}
