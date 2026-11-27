//! Pumpkin command: "/eaglerxpumpkin info" — reports version, configuration,
//! and runtime status to the operator.
use crate::runtime::Runtime;
use pumpkin_plugin_api::{
    Context, Server,
    command::{Arg, Command, CommandError, CommandNode, CommandSender, ConsumedArgs},
    commands::CommandHandler,
    permission::{Permission, PermissionDefault, PermissionLevel},
    text::TextComponent,
};
use std::sync::{Arc, Mutex};

const PERMISSION: &str = "eaglerx-pumpkin:command.info";

pub fn register(
    context: &Context,
    runtime: Arc<Mutex<Option<Runtime>>>,
) -> Result<(), String> {
    if let Err(e) = context.register_permission(&Permission {
        node: PERMISSION.into(),
        description: "View EaglerXPumpkin server information".into(),
        default: PermissionDefault::Op(PermissionLevel::One),
        children: vec![],
    }) && !e.to_lowercase().contains("already registered")
    {
        return Err(format!("permission registration failed: {e}"));
    }

    let info_node = CommandNode::literal("info".into()).execute(Handler {
        runtime: Arc::clone(&runtime),
        subcmd: None,
    });
    let stats_node = CommandNode::literal("stats".into()).execute(Handler {
        runtime: Arc::clone(&runtime),
        subcmd: Some("stats".to_string()),
    });
    let config_node = CommandNode::literal("config".into()).execute(Handler {
        runtime: Arc::clone(&runtime),
        subcmd: Some("config".to_string()),
    });

    let command = Command::new(
        &["eaglerxpumpkin".to_string()],
        "EaglerXPumpkin gateway commands",
    );
    context.register_command(command.then(info_node).then(stats_node).then(config_node), PERMISSION);

    Ok(())
}

struct Handler {
    runtime: Arc<Mutex<Option<Runtime>>>,
    subcmd: Option<String>,
}

impl Clone for Handler {
    fn clone(&self) -> Self {
        Self {
            runtime: Arc::clone(&self.runtime),
            subcmd: self.subcmd.clone(),
        }
    }
}

fn sender_send(sender: &CommandSender, text: &str) {
    sender.send_message(TextComponent::text(text));
}

impl CommandHandler for Handler {
    fn handle(
        &self,
        sender: CommandSender,
        _server: Server,
        args: ConsumedArgs,
    ) -> Result<i32, CommandError> {
        if !sender.has_permission(&_server, PERMISSION) {
            return Err(CommandError::PermissionDenied);
        }

        let sub = match args.get_value("sub") {
            Arg::Simple(s) => s.to_string(),
            _ => String::new(),
        };

        match (self.subcmd.as_deref(), sub.as_str()) {
            (Some("stats"), _) | (_, "stats") => Self::report_stats(self, &sender),
            (Some("config"), _) | (_, "config") => Self::report_config(self, &sender),
            _ => Self::report_full(self, &sender),
        }

        Ok(1)
    }
}

impl Handler {
    fn report_full(&self, sender: &CommandSender) {
        sender_send(sender, "══════════════════════════════════════════");
        sender_send(sender, "  EaglerXPumpkin — Server Information");
        sender_send(sender, "══════════════════════════════════════════");

        let version = env!("CARGO_PKG_VERSION");
        let name = env!("CARGO_PKG_NAME");
        sender_send(sender, &format!("  Version:  {version}"));
        sender_send(sender, &format!("  Package:  {name}"));

        match self.runtime.lock() {
            Ok(mut guard) => match guard.as_mut() {
                Some(rt) => self.report_details(sender, rt),
                None => {
                    sender_send(sender, "  Status:   Not loaded (plugin unloaded)");
                }
            },
            Err(_) => {
                sender_send(sender, "  [Runtime lock unavailable]");
            }
        }

        sender_send(sender, "══════════════════════════════════════════");
    }

    fn report_details(&self, sender: &CommandSender, rt: &Runtime) {
        match rt.local_addr() {
            Ok(addr) => {
                sender_send(sender, &format!("  Listening: {addr}"));
            }
            Err(_) => {
                sender_send(sender, "  Listening: (listener not available)");
            }
        }

        let cfg = rt.config();
        sender_send(sender, &format!("  Backend:  {}:{}", cfg.backend_address, cfg.backend_port));
        sender_send(
            sender,
            &format!(
                "  Protocol: {} (protocols {}–{})",
                cfg.minecraft_protocol,
                cfg.minecraft_protocol_range().0,
                cfg.minecraft_protocol_range().1
            ),
        );
        sender_send(sender, &format!("  Max connections: {}", cfg.max_connections));

        let active = rt.connection_count();
        let playing = rt.playing_count();
        sender_send(sender, &format!("  Connections: {active} (playing: {playing})"));

        let queued = rt.total_queued_bytes();
        let queued_display = if queued > 1_048_576 {
            format!("{:.2} MiB", queued as f64 / 1_048_576.0)
        } else if queued > 1_024 {
            format!("{:.2} KiB", queued as f64 / 1_024.0)
        } else {
            format!("{queued} B")
        };
        sender_send(sender, &format!("  Queue: {queued_display}"));

        if cfg.dynamic_notifications {
            sender_send(sender, "  Notifications: enabled");
        } else {
            sender_send(sender, "  Notifications: disabled");
        }

        if !cfg.ip_allowlist.is_empty() {
            sender_send(
                sender,
                &format!(
                    "  IP allowlist: {} entries",
                    cfg.ip_allowlist.len()
                ),
            );
        }
        if !cfg.ip_blocklist.is_empty() {
            sender_send(
                sender,
                &format!("  IP blocklist: {} entries", cfg.ip_blocklist.len()),
            );
        }

        sender_send(
            sender,
            &format!(
                "  Accept limit: {} per minute",
                cfg.connections_per_minute
            ),
        );

        if cfg.max_memory_bytes.is_some() {
            sender_send(
                sender,
                &format!(
                    "  Memory budget: {} bytes",
                    cfg.max_memory_bytes.unwrap_or(0)
                ),
            );
        } else {
            sender_send(sender, "  Memory budget: unlimited");
        }

        // History stats
        sender_send(sender, "  ── Connection History ──");
        sender_send(sender, &format!("    Accepted:  {}", rt.accepted()));
        sender_send(sender, &format!("    Closed:    {}", rt.closed()));
        sender_send(sender, &format!("    Refused:   {}", rt.refused()));
        sender_send(sender, &format!("    Filtered:  {}", rt.filtered()));
        sender_send(sender, &format!("    Rate-limited: {}", rt.rate_limited()));
        sender_send(sender, &format!("    Peak connections: {}", rt.peak_connections()));
        sender_send(sender, &format!("    Peak playing: {}", rt.peak_playing()));

        let players = rt.active_players();
        if !players.is_empty() {
            sender_send(sender, "  ── Active Players ──");
            for name in &players {
                sender_send(sender, &format!("    - {name}"));
            }
        }

        sender_send(sender, "══════════════════════════════════════════");
    }

    fn report_stats(&self, sender: &CommandSender) {
        sender_send(sender, "── Runtime Statistics ──");

        match self.runtime.lock() {
            Ok(mut guard) => match guard.as_mut() {
                Some(rt) => {
                    rt.poll(); // Force a stats update

                    let active = rt.connection_count();
                    let playing = rt.playing_count();

                    sender_send(sender, &format!("  Active connections: {active}"));
                    sender_send(sender, &format!("  Playing players:    {playing}"));
                    sender_send(
                        sender,
                        &format!(
                            "  Peak connections:   {}",
                            rt.peak_connections()
                        ),
                    );
                    sender_send(
                        sender,
                        &format!("  Peak playing:       {}", rt.peak_playing()),
                    );

                    sender_send(sender, "  ── History ──");
                    sender_send(sender, &format!("  Accepted:  {}", rt.accepted()));
                    sender_send(sender, &format!("  Closed:    {}", rt.closed()));
                    sender_send(sender, &format!("  Refused:   {}", rt.refused()));
                    sender_send(sender, &format!("  Filtered:  {}", rt.filtered()));
                    sender_send(
                        sender,
                        &format!(
                            "  Rate-limited: {}",
                            rt.rate_limited()
                        ),
                    );

                    let queued = rt.total_queued_bytes();
                    sender_send(
                        sender,
                        &format!(
                            "  Queue: {} bytes",
                            if queued > 1_048_576 {
                                format!("{:.2} MiB", queued as f64 / 1_048_576.0)
                            } else if queued > 1_024 {
                                format!("{:.2} KiB", queued as f64 / 1_024.0)
                            } else {
                                format!("{queued} B")
                            }
                        ),
                    );

                    let players = rt.active_players();
                    if !players.is_empty() {
                        sender_send(sender, "  ── Active Players ──");
                        for name in &players {
                            sender_send(sender, &format!("    - {name}"));
                        }
                    }
                }
                None => {
                    sender_send(sender, "  Gateway is not loaded.");
                }
            },
            Err(_) => {
                sender_send(sender, "  Runtime lock unavailable.");
            }
        }

        sender_send(sender, "── End ──");
    }

    fn report_config(&self, sender: &CommandSender) {
        sender_send(sender, "── Loaded Configuration ──");

        match self.runtime.lock() {
            Ok(mut guard) => match guard.as_mut() {
                Some(rt) => {
                    let cfg = rt.config();

                    sender_send(sender, "  ── Network ──");
                    sender_send(
                        sender,
                        &format!(
                            "  listen_address:   {}",
                            cfg.listen_address
                        ),
                    );
                    sender_send(sender, &format!("  listen_port:      {}", cfg.listen_port));
                    sender_send(
                        sender,
                        &format!(
                            "  backend_address:  {}",
                            cfg.backend_address
                        ),
                    );
                    sender_send(
                        sender,
                        &format!("  backend_port:     {}", cfg.backend_port),
                    );
                    sender_send(
                        sender,
                        &format!("  server_address:   {}", cfg.server_address),
                    );

                    sender_send(sender, "  ── Protocol ──");
                    sender_send(
                        sender,
                        &format!(
                            "  minecraft_protocol: {}",
                            cfg.minecraft_protocol
                        ),
                    );
                    if cfg.min_minecraft_protocol.is_some() {
                        sender_send(
                            sender,
                            &format!(
                                "  min_minecraft_protocol: {:?}",
                                cfg.min_minecraft_protocol
                            ),
                        );
                        sender_send(
                            sender,
                            &format!(
                                "  max_minecraft_protocol: {:?}",
                                cfg.max_minecraft_protocol
                            ),
                        );
                    }

                    sender_send(sender, "  ── Limits ──");
                    sender_send(
                        sender,
                        &format!("  max_connections: {}", cfg.max_connections),
                    );
                    sender_send(
                        sender,
                        &format!(
                            "  handshake_timeout_secs: {}",
                            cfg.handshake_timeout_secs
                        ),
                    );
                    sender_send(
                        sender,
                        &format!("  idle_timeout_secs: {}", cfg.idle_timeout_secs),
                    );
                    sender_send(
                        sender,
                        &format!(
                            "  connections_per_minute: {}",
                            cfg.connections_per_minute
                        ),
                    );
                    sender_send(
                        sender,
                        &format!(
                            "  diagnostics_interval_secs: {}",
                            cfg.diagnostics_interval_secs
                        ),
                    );

                    sender_send(sender, "  ── Features ──");
                    sender_send(
                        sender,
                        &format!(
                            "  dynamic_notifications: {}",
                            cfg.dynamic_notifications
                        ),
                    );

                    if cfg.max_memory_bytes.is_some() {
                        sender_send(
                            sender,
                            &format!(
                                "  max_memory_bytes: {}",
                                cfg.max_memory_bytes.unwrap_or(0)
                            ),
                        );
                    } else {
                        sender_send(
                            sender,
                            "  max_memory_bytes: unlimited",
                        );
                    }

                    if cfg.motd_icon.is_some() {
                        sender_send(
                            sender,
                            "  motd_icon: custom data URI",
                        );
                    } else {
                        sender_send(
                            sender,
                            "  motd_icon: built-in (64x64 PNG)",
                        );
                    }

                    if !cfg.ip_allowlist.is_empty() {
                        sender_send(
                            sender,
                            &format!(
                                "  ip_allowlist: {} entries",
                                cfg.ip_allowlist.len()
                            ),
                        );
                    }
                    if !cfg.ip_blocklist.is_empty() {
                        sender_send(
                            sender,
                            &format!(
                                "  ip_blocklist: {} entries",
                                cfg.ip_blocklist.len()
                            ),
                        );
                    }

                    if cfg.pause_menu_button != String::new() {
                        sender_send(
                            sender,
                            &format!(
                                "  pause_menu_button: {}",
                                cfg.pause_menu_button
                            ),
                        );
                        sender_send(
                            sender,
                            &format!(
                                "  pause_menu_url: {}",
                                cfg.pause_menu_url
                            ),
                        );
                    }

                    sender_send(sender, "  ── MOTD ──");
                    sender_send(sender, &format!("  motd: {}", cfg.motd));
                    if !cfg.motd_frames.is_empty() {
                        sender_send(
                            sender,
                            &format!(
                                "  motd_frames: {} frames",
                                cfg.motd_frames.len()
                            ),
                        );
                    }
                    sender_send(
                        sender,
                        &format!(
                            "  motd_interval_ms: {}",
                            cfg.motd_interval_ms
                        ),
                    );
                    sender_send(
                        sender,
                        &format!(
                            "  motd_close_after_ms: {}",
                            cfg.motd_close_after_ms
                        ),
                    );

                    sender_send(sender, "── End ──");
                }
                None => {
                    sender_send(sender, "  Gateway is not loaded.");
                }
            },
            Err(_) => {
                sender_send(sender, "  Runtime lock unavailable.");
            }
        }
    }
}
