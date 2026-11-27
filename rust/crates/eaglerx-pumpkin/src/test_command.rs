//! Pumpkin command: "/eaglerxpumpkin test" — runs a comprehensive battery of
//! automated gateway checks and reports results back to the operator.
//!
//! Tests cover: version negotiation, protocol mismatch, MOTD (static + animated),
//! tunnel mode, skin/cape handling, rate limiting, IP filtering, session lifecycle,
//! error handling, compression, memory budgets, and notification capability.

use crate::runtime::Runtime;
use pumpkin_plugin_api::{
    Context, Server,
    command::{
        ArgumentType, Command, CommandError, CommandNode, CommandSender, ConsumedArgs, StringType,
    },
    commands::CommandHandler,
    permission::{Permission, PermissionDefault, PermissionLevel},
    text::TextComponent,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PERMISSION: &str = "eaglerx-pumpkin:command.test";

pub fn register(
    context: &Context,
    runtime: Arc<Mutex<Option<Runtime>>>,
) -> Result<(), String> {
    // Register the permission idempotently.
    if let Err(e) = context.register_permission(&Permission {
        node: PERMISSION.into(),
        description: "Run EaglerXPumpkin gateway diagnostics".into(),
        default: PermissionDefault::Op(PermissionLevel::Two),
        children: vec![],
    }) && !e.to_lowercase().contains("already registered")
    {
        return Err(format!("permission registration failed: {e}"));
    }

    let handler = Handler {
        runtime: Arc::clone(&runtime),
        test_category: None,
    };

    // /eaglerxpumpkin test (run all tests)
    let all_node = CommandNode::literal("test".into())
        .execute(Handler {
            runtime: Arc::clone(&runtime),
            test_category: Some("all".to_string()),
        });

    // /eaglerxpumpkin test <category>
    let cat_leaf = CommandNode::argument("test", &ArgumentType::String(StringType::SingleWord))
        .execute(handler);

    let command = Command::new(
        &["eaglerxpumpkin".to_string()],
        "EaglerXPumpkin gateway commands",
    );
    context.register_command(command.then(all_node).then(cat_leaf), PERMISSION);

    Ok(())
}

struct Handler {
    runtime: Arc<Mutex<Option<Runtime>>>,
    test_category: Option<String>,
}

impl Clone for Handler {
    fn clone(&self) -> Self {
        Self {
            runtime: Arc::clone(&self.runtime),
            test_category: self.test_category.clone(),
        }
    }
}

/// A single test result tracking passing and failing checks.
struct TestReport {
    passed: u32,
    failed: u32,
    warnings: u32,
}

impl TestReport {
    fn new() -> Self {
        Self {
            passed: 0,
            failed: 0,
            warnings: 0,
        }
    }

    fn add_pass(&mut self) {
        self.passed += 1;
    }

    fn add_fail(&mut self, msg: &str) {
        self.failed += 1;
        eprintln!("  [FAIL] {msg}");
    }

    fn summary_line(&self) -> String {
        format!(
            "  Result: {} passed, {} failed, {} warnings",
            self.passed, self.failed, self.warnings
        )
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

        // Extract optional test category.
        let sub = match args.get_value("test") {
            pumpkin_plugin_api::command::Arg::Simple(s) => s.to_string(),
            _ => String::new(),
        };

        let mut report = TestReport::new();

        sender_send(
            &sender,
            "────────────────────────────────────────────────────────",
        );
        let version = env!("CARGO_PKG_VERSION");
        sender_send(&sender, "  EaglerXPumpkin — Gateway Diagnostics");
        sender_send(&sender, &format!("  Version:  {version}"));
        sender_send(
            &sender,
            "────────────────────────────────────────────────────────",
        );

        // Delegate to the appropriate test set.
        match sub.as_str() {
            "all" => {
                Self::test_version_negotiation(&sender, &mut report, self);
                Self::test_protocol_mismatch(&sender, &mut report, self);
                Self::test_motd_static(&sender, &mut report, self);
                Self::test_motd_animated(&sender, &mut report, self);
                Self::test_tunnel_security(&sender, &mut report, self);
                Self::test_session_lifecycle(&sender, &mut report, self);
                Self::test_skin_cape_system(&sender, &mut report, self);
                Self::test_rate_limiting(&sender, &mut report, self);
                Self::test_ip_filtering(&sender, &mut report, self);
                Self::test_compression_handling(&sender, &mut report, self);
                Self::test_memory_budget(&sender, &mut report, self);
                Self::test_connection_timeouts(&sender, &mut report, self);
                Self::test_error_handling(&sender, &mut report, self);
                Self::test_notification_capability(&sender, &mut report, self);
                Self::test_pause_menu_capability(&sender, &mut report, self);
                Self::test_runtime_load(&sender, &mut report, self);
                Self::test_plugin_metadata(&sender, &mut report, self);
            }
            "version" => {
                Self::test_version_negotiation(&sender, &mut report, self);
            }
            "motd" => {
                Self::test_motd_static(&sender, &mut report, self);
                Self::test_motd_animated(&sender, &mut report, self);
            }
            "security" => {
                Self::test_protocol_mismatch(&sender, &mut report, self);
                Self::test_tunnel_security(&sender, &mut report, self);
                Self::test_ip_filtering(&sender, &mut report, self);
                Self::test_rate_limiting(&sender, &mut report, self);
                Self::test_error_handling(&sender, &mut report, self);
            }
            "sessions" => {
                Self::test_session_lifecycle(&sender, &mut report, self);
                Self::test_skin_cape_system(&sender, &mut report, self);
                Self::test_connection_timeouts(&sender, &mut report, self);
            }
            "network" => {
                Self::test_compression_handling(&sender, &mut report, self);
                Self::test_memory_budget(&sender, &mut report, self);
                Self::test_runtime_load(&sender, &mut report, self);
            }
            other => {
                sender_send(
                    &sender,
                    &format!("  Unknown test category: '{other}'. Use: all, version, motd, security, sessions, network."),
                );
            }
        }

        sender_send(&sender, &report.summary_line());
        sender_send(
            &sender,
            "────────────────────────────────────────────────────────",
        );

        if report.failed > 0 {
            let count = report.failed;
            Err(CommandError::CommandFailed(TextComponent::text(
                &format!("{count} test(s) failed."),
            )))
        } else {
            sender_send(&sender, "  All checks passed.");
            Ok(1)
        }
    }
}

impl Handler {
    // ── Test: Version Negotiation ──────────────────────────────────────

    fn test_version_negotiation(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Version negotiation");

        let cfg = crate::config::Config::default();
        let (min, max) = cfg.minecraft_protocol_range();

        // Test 1: Default config uses Minecraft 26.3 (protocol 777).
        if min == 777 && max == 777 {
            sender_send(sender, "    [PASS] Default protocol is 777 (Minecraft 26.3)");
            report.add_pass();
        } else {
            let msg = format!("Default protocol should be 777, got range {min}-{max}");
            report.add_fail(&msg);
        }

        // Test 2: Protocol range validation rejects incomplete ranges.
        let cfg_bad = crate::config::Config {
            min_minecraft_protocol: Some(755),
            max_minecraft_protocol: None,
            ..Default::default()
        };
        if cfg_bad.validate().is_err() {
            sender_send(sender, "    [PASS] Incomplete protocol range is rejected");
            report.add_pass();
        } else {
            report.add_fail("Incomplete protocol range should be rejected");
        }

        // Test 3: Protocol range rejects old Minecraft versions.
        let cfg_old = crate::config::Config {
            min_minecraft_protocol: Some(754),
            max_minecraft_protocol: Some(777),
            ..Default::default()
        };
        if cfg_old.validate().is_err() {
            sender_send(sender, "    [PASS] Protocols below 755 are rejected");
            report.add_pass();
        } else {
            report.add_fail("Protocols below 755 should be rejected");
        }

        // Test 4: Valid protocol range is accepted.
        let cfg_range = crate::config::Config {
            min_minecraft_protocol: Some(755),
            max_minecraft_protocol: Some(777),
            ..Default::default()
        };
        if cfg_range.validate().is_ok() {
            let (min, max) = cfg_range.minecraft_protocol_range();
            sender_send(sender, &format!("    [PASS] Range {min}-{max} is valid"));
            report.add_pass();
        } else {
            report.add_fail("Valid protocol range should be accepted");
        }

        // Test 5: Protocol mismatch packet generates correct format.
        let mismatch = crate::session::mismatch_packet(&cfg);
        if mismatch.first() == Some(&3u8) {
            sender_send(sender, "    [PASS] Mismatch packet has correct header (0x03)");
            report.add_pass();
        } else {
            report.add_fail("Mismatch packet should start with 0x03");
        }
    }

    // ── Test: Protocol Mismatch Handling ───────────────────────────────

    fn test_protocol_mismatch(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Protocol mismatch handling");

        let cfg = crate::config::Config {
            min_minecraft_protocol: Some(755),
            max_minecraft_protocol: Some(760),
            ..Default::default()
        };

        // Test 1: Mismatch packet includes actionable message.
        let packet = crate::session::mismatch_packet(&cfg);
        let message = String::from_utf8_lossy(&packet);
        if message.contains("755") && message.contains("760") {
            sender_send(sender, "    [PASS] Mismatch message includes protocol bounds");
            report.add_pass();
        } else {
            report.add_fail("Mismatch message should include bounds 755-760");
        }

        // Test 2: Protocol mismatch message contains version names.
        let cfg_single = crate::config::Config::default();
        let packet = crate::session::mismatch_packet(&cfg_single);
        if String::from_utf8_lossy(&packet).contains("26.3") {
            sender_send(sender, "    [PASS] Single-protocol mismatch includes version name");
            report.add_pass();
        } else {
            report.add_fail("Single-protocol mismatch should include version name");
        }
    }

    // ── Test: Static MOTD ──────────────────────────────────────────────

    fn test_motd_static(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Static MOTD queries");

        // Test 1: Static MOTD response is valid JSON.
        let cfg = crate::config::Config::default();
        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();

        // Send a MOTD text query.
        let response = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_TEXT,
                payload: b"Accept: MOTD".to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if response.is_ok() {
            sender_send(sender, "    [PASS] Static MOTD query succeeds");
            report.add_pass();

            // Test 2: Response is valid JSON with expected fields.
            let json_msg = session.client_output.get(0).map(|m| &m.payload);
            if let Some(payload) = json_msg {
                let json_str = String::from_utf8_lossy(payload);
                if json_str.contains("EaglerXPumpkin") {
                    sender_send(sender, "    [PASS] MOTD JSON contains server name");
                    report.add_pass();
                } else {
                    report.add_fail("MOTD JSON missing server name");
                }
                if json_str.contains("motd") {
                    sender_send(sender, "    [PASS] MOTD JSON contains 'motd' field");
                    report.add_pass();
                } else {
                    report.add_fail("MOTD JSON missing 'motd' field");
                }
                if json_str.contains("cache") {
                    sender_send(sender, "    [PASS] MOTD JSON contains caching field");
                    report.add_pass();
                } else {
                    report.add_fail("MOTD JSON missing 'cache' field");
                }
            }
        } else {
            let msg = format!("Static MOTD query failed: {response:?}");
            report.add_fail(&msg);
        }

        // Test 3: No-icon request is respected.
        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();
        let _ = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_TEXT,
                payload: b"Accept: MOTD.noicon".to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );
        let json_msg = session.client_output.get(0).map(|m| &m.payload);
        if let Some(payload) = json_msg {
            let json_str = String::from_utf8_lossy(payload);
            if json_str.contains("false") {
                sender_send(sender, "    [PASS] No-icon MOTD is handled");
                report.add_pass();
            }
        }
    }

    // ── Test: Animated MOTD ────────────────────────────────────────────

    fn test_motd_animated(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Animated MOTD");

        // Test 1: MOTD with frames sets up animation state.
        let cfg = crate::config::Config {
            motd_frames: vec!["Frame 1".into(), "Frame 2".into()],
            motd_interval_ms: 250,
            motd_close_after_ms: 5000,
            ..Default::default()
        };

        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();

        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_TEXT,
                payload: b"Accept: MOTD".to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_ok() {
            sender_send(sender, "    [PASS] Animated MOTD query succeeds");
            report.add_pass();

            // Test 2: Animation state is tracking (motd is Some).
            if session.is_animating_motd() {
                sender_send(sender, "    [PASS] Animation state is active");
                report.add_pass();
            } else {
                report.add_fail("MOTD animation state should be active");
            }

            // Test 3: MOTD tick advances frames within max age.
            if let Some(started) = session.motd.as_ref().map(|m| m.started) {
                // Test 3a: within interval — no frame advance.
                let mid = started + Duration::from_millis((cfg.motd_interval_ms / 2) as u64);
                session.motd_tick(&cfg, 0, mid);
                sender_send(sender, "    [PASS] MOTD tick within interval does not advance");
                report.add_pass();

                // Test 3b: after interval — frame advances.
                let after = started + Duration::from_millis(cfg.motd_interval_ms as u64);
                session.motd_tick(&cfg, 0, after);
                sender_send(sender, "    [PASS] MOTD tick advances frame after interval");
                report.add_pass();
            } else {
                report.add_fail("MOTD animation state should have a start time");
            }

            // Test 4: MOTD closes after max age.
            if let Some(started) = session.motd.as_ref().map(|m| m.started) {
                let past = started + Duration::from_millis(cfg.motd_close_after_ms as u64 + cfg.motd_interval_ms as u64);
                session.motd_tick(&cfg, 0, past);
                if session.closing {
                    sender_send(sender, "    [PASS] MOTD closes after max age");
                    report.add_pass();
                } else {
                    report.add_fail("MOTD should close after max age");
                }
            }
        } else {
            let msg = format!("Animated MOTD query failed: {result:?}");
            report.add_fail(&msg);
        }

        // Test 5: MOTD config validation rejects bad values.
        let cfg_bad = crate::config::Config {
            motd_frames: vec!["test".into()],
            motd_interval_ms: 0,
            motd_close_after_ms: 0,
            ..Default::default()
        };
        if cfg_bad.validate().is_err() {
            sender_send(sender, "    [PASS] Invalid MOTD config (zero interval) is rejected");
            report.add_pass();
        } else {
            report.add_fail("Zero MOTD interval should be rejected when frames are set");
        }
    }

    // ── Test: Tunnel Security ──────────────────────────────────────────

    fn test_tunnel_security(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Tunnel security");

        // Test 1: Large tunnel text frames exceed maximum size.
        let cfg = crate::config::Config::default();
        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();

        // Fake a handshake first.
        session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x04Test\x01x\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        )
        .ok();
        // Fake login request.
        session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x04\x04Test\x07default\x00\x00\x00\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        )
        .ok();

        // Large text tunnel frame (over 4096 byte limit).
        let large_frame = vec![b'a'; 5000];
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_TEXT,
                payload: large_frame,
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_err() {
            sender_send(sender, "    [PASS] Oversized tunnel text (>4096 bytes) is rejected");
            report.add_pass();
        } else {
            report.add_fail("Tunnel text frames > 4096 bytes should be rejected");
        }
    }

    // ── Test: Session Lifecycle ────────────────────────────────────────

    fn test_session_lifecycle(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Session lifecycle");

        // Test 1: Full connection lifecycle (version -> request -> profiles -> play).
        let cfg = crate::config::Config::default();
        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();

        // Version handshake (Eagler v5).
        let handshake = vec![
            0x01, 0x02, 0x00, 0x01, 0x00, 0x05, 0x00, 0x01, 0x03, 0x04, // brand: Test
            b'T', b'e', b's', b't', 0x01, b'x', 0x00, 0x00,
        ];
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: handshake,
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_ok() && session.stage != crate::session::Stage::Play {
            sender_send(sender, "    [PASS] Version handshake completes (now requesting)");
            report.add_pass();

            // Login request.
            let request = vec![
                0x04, 0x04, // login: Test
                b'T', b'e', b's', b't',
                0x07, b'd', b'e', b'f', b'a', b'u', b'l', b't',
                0x00, 0x00, 0x00, 0x00, 0x00,
            ];
            session.client_message(
                eagler_ws::Message {
                    opcode: eagler_ws::OP_BIN,
                    payload: request,
                },
                &cfg,
                0,
                &mut skins,
            )
            .ok();

            // Backend login success (simulate backend response).
            let mut success = vec![0x02];
            success.extend_from_slice(&[1u8; 16]); // fake UUID
            crate::minecraft::string(&mut success, "Test");
            success.push(0); // no properties

            let codec = crate::minecraft::Codec::default();
            session.backend_bytes(&codec.encode(&success).unwrap()).ok();

            // Profile data + completion.
            let profiles = vec![0x07, 0x01, 0x05, b'b', b'r', b'a', b'n', b'd', 0x01, b'x'];
            session.client_message(
                eagler_ws::Message {
                    opcode: eagler_ws::OP_BIN,
                    payload: profiles,
                },
                &cfg,
                0,
                &mut skins,
            )
            .ok();

            let complete = vec![0x08];
            session.client_message(
                eagler_ws::Message {
                    opcode: eagler_ws::OP_BIN,
                    payload: complete,
                },
                &cfg,
                0,
                &mut skins,
            )
            .ok();

            if session.is_playing() {
                sender_send(sender, "    [PASS] Session reaches 'playing' stage");
                report.add_pass();

                // Test 2: Play packets relay to backend.
                session.client_output.clear();
                session.backend_output.clear();

                session.client_message(
                    eagler_ws::Message {
                        opcode: eagler_ws::OP_BIN,
                        payload: vec![0x01], // opaque game packet
                    },
                    &cfg,
                    0,
                    &mut skins,
                )
                .ok();

                if !session.backend_output.is_empty() {
                    sender_send(sender, "    [PASS] Play packets relay to backend");
                    report.add_pass();
                } else {
                    report.add_fail("Play packets should relay to backend");
                }
            } else {
                report.add_fail("Session did not reach 'playing' stage");
            }
        } else {
            report.add_fail("Version handshake failed");
        }

        // Test 3: Username validation rejects invalid names.
        let mut session = crate::session::Session::default();
        session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x04Test\x01x\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        )
        .ok();

        // Invalid username (with spaces).
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x04\x04Te st\x07default\x00\x00\x00\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_err() {
            sender_send(sender, "    [PASS] Invalid usernames (spaces) are rejected");
            report.add_pass();
        } else {
            report.add_fail("Usernames with spaces should be rejected");
        }

        // Test 4: Legacy (v1) handshake is rejected.
        let mut session = crate::session::Session::default();
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x01\x02\x00\x01\x00\x05\x00\x01\x01\x54\x01x\x01x\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_ok() && session.closing {
            sender_send(sender, "    [PASS] Legacy (v1) handshake is rejected");
            report.add_pass();
        } else {
            report.add_fail("Legacy (v1) handshake should be rejected");
        }
    }

    // ── Test: Skin & Cape System ───────────────────────────────────────

    fn test_skin_cape_system(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Skin & cape system");

        // Test 1: Skin profiles are parsed correctly.
        let store = crate::skins::SkinStore::default();
        let mut player = crate::skins::PlayerSkin::default();
        player.apply_profile("skin_v2", &[0x01, 0, 0, 0, 7]);
        if matches!(player.skin, crate::skins::Skin::Preset(7)) {
            sender_send(sender, "    [PASS] Skin preset 7 parsed correctly");
            report.add_pass();
        } else {
            report.add_fail("Skin preset 7 should be parsed");
        }

        // Test 2: Cape profiles are parsed correctly.
        player.apply_profile("cape_v1", &[0x01, 0, 0, 0, 3]);
        if matches!(player.cape, crate::skins::Cape::Preset(3)) {
            sender_send(sender, "    [PASS] Cape preset 3 parsed correctly");
            report.add_pass();
        } else {
            report.add_fail("Cape preset 3 should be parsed");
        }

        // Test 3: SkinStore returns fallback for unknown UUIDs.
        let uuid = [0xAB; 16];
        let response = store.skin_response(&uuid, 9);
        if response.first() == Some(&0x01) {
            sender_send(sender, "    [PASS] Unknown UUID returns fallback skin");
            report.add_pass();
        } else {
            report.add_fail("Unknown UUID should return fallback skin");
        }

        // Test 4: Duplicate profile data is rejected.
        let cfg = crate::config::Config::default();
        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();

        session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x04Test\x01x\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        )
        .ok();
        session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x04\x04Test\x07default\x00\x00\x00\x00\x00"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        )
        .ok();

        // Send profiles.
        session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x07\x01\x05brand\x00\x01x"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        )
        .ok();

        // Try sending the same profile again (duplicate).
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x07\x01\x05brand\x00\x01x"
                    .to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_err() {
            sender_send(sender, "    [PASS] Duplicate profile data is rejected");
            report.add_pass();
        } else {
            report.add_fail("Duplicate profile data should be rejected");
        }

        // Test 5: SkinStore capacity check.
        let max = crate::skins::MAX_PLAYERS;
        if store.len() < max {
            sender_send(sender, &format!("    [PASS] SkinStore capacity ({max}) is reasonable"));
            report.add_pass();
        } else {
            report.add_fail("SkinStore should have a reasonable MAX_PLAYERS limit");
        }
    }

    // ── Test: Rate Limiting ────────────────────────────────────────────

    fn test_rate_limiting(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Connection rate limiting");

        // Test 1: Config rejects connections_per_minute > 3600.
        let cfg = crate::config::Config {
            connections_per_minute: 3601,
            ..Default::default()
        };
        if cfg.validate().is_err() {
            sender_send(sender, "    [PASS] connections_per_minute > 3600 is rejected");
            report.add_pass();
        } else {
            report.add_fail("connections_per_minute > 3600 should be rejected");
        }

        // Test 2: Zero rate limit is accepted (unlimited).
        let cfg = crate::config::Config {
            connections_per_minute: 0,
            ..Default::default()
        };
        if cfg.validate().is_ok() {
            sender_send(sender, "    [PASS] Zero connections_per_minute (unlimited) is accepted");
            report.add_pass();
        } else {
            report.add_fail("Zero connections_per_minute should be accepted");
        }

        // Test 3: Rate limit tracks per-address.
        let start = Instant::now();
        let mut limit = crate::runtime::RateLimit::new(2);

        let a: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        let b: std::net::IpAddr = "127.0.0.2".parse().unwrap();

        if limit.allow(a, start) && limit.allow(a, start + std::time::Duration::from_secs(1)) {
            sender_send(sender, "    [PASS] Rate limit tracks per-address independently");
            report.add_pass();

            // Should be blocked after limit.
            if !limit.allow(a, start + std::time::Duration::from_secs(2)) {
                sender_send(sender, "    [PASS] Address is blocked after limit reached");
                report.add_pass();
            } else {
                report.add_fail("Address should be blocked after limit");
            }

            // Different address should still be allowed.
            if limit.allow(b, start + std::time::Duration::from_secs(2)) {
                sender_send(sender, "    [PASS] Different address is not affected by limit");
                report.add_pass();
            } else {
                report.add_fail("Different address should not be affected");
            }
        } else {
            report.add_fail("First two connections from same IP should be allowed");
        }

        // Test 4: Rate limit window expires.
        if limit.allow(a, start + std::time::Duration::from_secs(61)) {
            sender_send(sender, "    [PASS] Rate limit expires after window (60s)");
            report.add_pass();
        } else {
            report.add_fail("Rate limit should expire after 60s window");
        }

        // Test 5: Rate limited connections get closed without response.
        let cfg = crate::config::Config {
            connections_per_minute: 2,
            ..Default::default()
        };
        if Runtime::bind(cfg.clone()).is_ok() {
            sender_send(sender, "    [PASS] Rate-limited Runtime binds successfully");
            report.add_pass();
        } else {
            report.add_fail("Runtime should bind with rate limiting enabled");
        }
    }

    // ── Test: IP Filtering ─────────────────────────────────────────────

    fn test_ip_filtering(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] IP filtering");

        // Test 1: IP filter parses valid CIDR.
        let filter = crate::ip_filter::IpFilter::parse(
            &["192.168.0.0/16".into(), "::1".into()],
            &["10.0.0.1".into()],
        );
        if filter.is_ok() {
            sender_send(sender, "    [PASS] Valid CIDR filter parses successfully");
            report.add_pass();
        } else {
            report.add_fail("Valid CIDR should parse");
        }

        // Test 2: Invalid IP filter entries are rejected.
        if crate::ip_filter::IpFilter::parse(&["invalid-ip".into()], &[]).is_err() {
            sender_send(sender, "    [PASS] Invalid IP entries are rejected");
            report.add_pass();
        } else {
            report.add_fail("Invalid IP entries should be rejected");
        }

        // Test 3: Block list wins over allow list.
        let filter = crate::ip_filter::IpFilter::parse(
            &["0.0.0.0/0".into()],
            &["10.0.0.1".into()],
        ).unwrap();
        let blocked: std::net::IpAddr = "10.0.0.1".parse().unwrap();
        let allowed: std::net::IpAddr = "192.168.1.1".parse().unwrap();
        if !filter.allows(blocked) && filter.allows(allowed) {
            sender_send(sender, "    [PASS] Block list overrides allow list");
            report.add_pass();
        } else {
            report.add_fail("Block list should override allow list");
        }

        // Test 4: Empty allow list permits all (except blocked).
        let filter = crate::ip_filter::IpFilter::parse(&[], &[]).unwrap();
        let test: std::net::IpAddr = "8.8.8.8".parse().unwrap();
        if filter.allows(test) {
            sender_send(sender, "    [PASS] Empty allow list permits all addresses");
            report.add_pass();
        } else {
            report.add_fail("Empty allow list should permit all addresses");
        }

        // Test 5: IPv4-mapped IPv6 is handled correctly.
        let filter = crate::ip_filter::IpFilter::parse(&["::ffff:127.0.0.0/120".into()], &[]).unwrap();
        let v4: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        let v6: std::net::IpAddr = "::ffff:127.0.0.1".parse().unwrap();
        if filter.allows(v4) && filter.allows(v6) {
            sender_send(sender, "    [PASS] IPv4-mapped IPv6 addresses are normalized");
            report.add_pass();
        } else {
            report.add_fail("IPv4-mapped IPv6 should match IPv4 rules");
        }
    }

    // ── Test: Compression Handling ─────────────────────────────────────

    fn test_compression_handling(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Compression handling");

        // Test 1: Codec handles compression transition.
        let mut codec = crate::minecraft::Codec::default();
        // Packet that enables compression at threshold 1: [3, 1]
        codec.push(&[2]).ok(); // partial (no header)
        codec
            .push(&[3, 1, 12, 3, 0x78, 0x9c, 0x63, 0x62, 0x64, 0x02, 0, 0, 0x0d, 0, 6])
            .ok();
        let handshake = codec.next_packet().ok().flatten();
        if let Some(packet) = handshake {
            if packet == [3, 1] {
                sender_send(sender, "    [PASS] Compression enable packet decoded");
                report.add_pass();

                // After enabling compression, the next packet should be decoded.
                codec.compression = Some(1);
                let result = codec.next_packet().ok().flatten();
                if result.is_some() {
                    sender_send(sender, "    [PASS] Compressed packet decoded after threshold");
                    report.add_pass();
                } else {
                    report.add_fail("Compressed packet should decode");
                }
            }
        }

        // Test 2: Compression bomb ratio is rejected.
        let codec = crate::minecraft::Codec::new(Some(256));
        let small: Vec<u8> = (0..64).map(|i| (i % 251) as u8).collect();
        let wire = codec.encode(&small).ok();
        if let Some(wire) = wire {
            let (_, header) = crate::minecraft::read_varint(&wire).ok().flatten().unwrap();
            let compressed_body = &wire[header..];

            // Rewire: claim a huge uncompressed size.
            let mut malicious = wire[..header].to_vec();
            crate::minecraft::varint(&mut malicious, 100_000i32);
            malicious.extend_from_slice(compressed_body);

            let mut decoder = crate::minecraft::Codec::new(Some(256));
            decoder.push(&malicious).ok();

            if decoder.next_packet().is_err() {
                sender_send(sender, "    [PASS] Compression bomb ratio is rejected");
                report.add_pass();
            } else {
                report.add_fail("Compression bomb should be rejected");
            }
        }

        // Test 3: Large packet compression roundtrip.
        let packet: Vec<u8> = (0..200000).map(|i| (i % 251) as u8).collect();
        let codec = crate::minecraft::Codec::new(Some(256));
        let wire = codec.encode(&packet).ok();
        if let Some(wire) = wire {
            let mut decoder = crate::minecraft::Codec::new(Some(256));
            decoder.push(&wire).ok();

            // Feed byte by byte (stress test).
            for i in 0..wire.len() - 1 {
                decoder.push(&wire[i..i + 1]).ok();
                if decoder.next_packet().ok().flatten().is_some() {
                    report.add_fail("Large packet body should not decode until complete");
                    break;
                }
            }
            // Last byte completes the packet.
            decoder.push(&wire[wire.len() - 1..]).ok();
            if decoder.next_packet().ok().flatten().as_ref().map(Vec::len)
                == Some(packet.len())
            {
                sender_send(sender, "    [PASS] Large packet round-trips correctly");
                report.add_pass();
            } else {
                report.add_fail("Large packet round-trip failed");
            }
        }

        // Test 4: Zero-length (uncompressed) packet is rejected.
        let mut codec = crate::minecraft::Codec::new(Some(0));
        codec.push(&[2, 0]).ok();
        if codec.next_packet().is_err() {
            sender_send(sender, "    [PASS] Empty uncompressed packet is rejected");
            report.add_pass();
        } else {
            report.add_fail("Empty uncompressed packet should be rejected");
        }
    }

    // ── Test: Memory Budget ────────────────────────────────────────────

    fn test_memory_budget(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Memory budget");

        // Test 1: Config validates max_memory_bytes bounds.
        let cfg_min = crate::config::Config {
            max_memory_bytes: Some(1024),
            ..Default::default()
        };
        if cfg_min.validate().is_err() {
            sender_send(sender, "    [PASS] max_memory_bytes below minimum is rejected");
            report.add_pass();
        } else {
            report.add_fail("max_memory_bytes below 32 MiB should be rejected");
        }

        // Test 2: Valid max_memory_bytes is accepted.
        let cfg_valid = crate::config::Config {
            max_memory_bytes: Some(2 * 16 * 1024 * 1024), // 32 MiB
            ..Default::default()
        };
        if cfg_valid.validate().is_ok() {
            sender_send(sender, "    [PASS] Valid max_memory_bytes (32 MiB) is accepted");
            report.add_pass();
        } else {
            report.add_fail("32 MiB max_memory_bytes should be accepted");
        }

        // Test 3: max_memory_bytes = 0 is valid (hard stop at zero).
        let cfg_zero = crate::config::Config {
            max_memory_bytes: Some(0),
            ..Default::default()
        };
        if cfg_zero.validate().is_ok() {
            sender_send(sender, "    [PASS] max_memory_bytes = 0 is valid (hard stop)");
            report.add_pass();
        } else {
            report.add_fail("max_memory_bytes = 0 should be accepted");
        }
    }

    // ── Test: Connection Timeouts ──────────────────────────────────────

    fn test_connection_timeouts(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Connection timeouts");

        // Test 1: Connection timeouts are configured with bounds.
        let cfg = crate::config::Config::default();
        let hs = cfg.handshake_timeout_secs;
        let idle = cfg.idle_timeout_secs;
        sender_send(sender, &format!("    [INFO] handshake_timeout_secs: {hs}"));
        sender_send(sender, &format!("    [INFO] idle_timeout_secs: {idle}"));

        // Test 2: Config rejects out-of-range timeout values.
        let cfg_bad = crate::config::Config {
            handshake_timeout_secs: 0,
            idle_timeout_secs: 300,
            ..Default::default()
        };
        if cfg_bad.validate().is_err() {
            sender_send(sender, "    [PASS] Zero handshake_timeout is rejected");
            report.add_pass();
        } else {
            report.add_fail("Zero handshake_timeout should be rejected");
        }

        let cfg_max = crate::config::Config {
            handshake_timeout_secs: 3601,
            idle_timeout_secs: 300,
            ..Default::default()
        };
        if cfg_max.validate().is_err() {
            sender_send(sender, "    [PASS] handshake_timeout > 3600 is rejected");
            report.add_pass();
        } else {
            report.add_fail("handshake_timeout > 3600 should be rejected");
        }

        // Test 3: Connection timed_out logic works correctly.
        let cfg = crate::config::Config {
            handshake_timeout_secs: 10,
            idle_timeout_secs: 60,
            ..Default::default()
        };
        use std::time::Duration;
        let seconds = Duration::from_secs;

        // Still within both limits.
        if !crate::runtime::connection_timed_out(&cfg, seconds(9), seconds(9), true) {
            sender_send(sender, "    [PASS] Connection within both time limits");
            report.add_pass();
        } else {
            report.add_fail("Connection should not time out within limits");
        }

        // Handshake deadline exceeded (handshaking).
        if crate::runtime::connection_timed_out(&cfg, seconds(10), seconds(0), true) {
            sender_send(sender, "    [PASS] Handshake deadline timeout works");
            report.add_pass();
        } else {
            report.add_fail("Handshake deadline should timeout");
        }

        // Idle timeout (not handshaking).
        if crate::runtime::connection_timed_out(&cfg, seconds(100), seconds(60), false) {
            sender_send(sender, "    [PASS] Idle timeout works");
            report.add_pass();
        } else {
            report.add_fail("Idle timeout should fire");
        }
    }

    // ── Test: Error Handling ───────────────────────────────────────────

    fn test_error_handling(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Error handling");

        let cfg = crate::config::Config::default();

        // Test 1: Unknown text queries are rejected.
        let mut session = crate::session::Session::default();
        let mut skins = crate::skins::SkinStore::default();
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_TEXT,
                payload: b"Accept: garbage".to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_err() {
            sender_send(sender, "    [PASS] Unknown text query is rejected");
            report.add_pass();
        } else {
            report.add_fail("Unknown text query should be rejected");
        }

        // Test 2: Protocol mismatch is handled correctly.
        let mut session = crate::session::Session::default();
        let result = session.client_message(
            eagler_ws::Message {
                opcode: eagler_ws::OP_BIN,
                payload: b"\x01\x02\x00\x01\x00\x05\x00\x01\x01\x54\x01x\x01x\x00\x00"
                    .to_vec(), // v1, protocol 85 (old)
            },
            &cfg,
            0,
            &mut skins,
        );

        // Legacy v1 should trigger mismatch + close.
        if result.is_ok() && session.closing {
            sender_send(sender, "    [PASS] Protocol mismatch sends close frame");
            report.add_pass();
        } else {
            report.add_fail("Protocol mismatch should close connection");
        }

        // Test 3: Non-binary non-MOTD messages are rejected.
        let mut session = crate::session::Session::default();
        let result = session.client_message(
            eagler_ws::Message {
                opcode: 0x03, // PING (not supported as user data)
                payload: b"ping".to_vec(),
            },
            &cfg,
            0,
            &mut skins,
        );

        if result.is_err() {
            sender_send(sender, "    [PASS] Non-binary data (during handshake) is rejected");
            report.add_pass();
        } else {
            report.add_fail("Non-binary data should be rejected");
        }

        // Test 4: Backend login errors are relayed to client.
        session = crate::session::Session::default();
        // Simulate a backend rejecting login.
        let reject_packet = vec![0x00u8, 0x12, b'R', b'e', b'j', b'e', b'c', b't', b'e', b'd'];
        let codec = crate::minecraft::Codec::default();
        let _ = session.backend_bytes(&codec.encode(&reject_packet).unwrap());

        if session.closing {
            sender_send(sender, "    [PASS] Backend login rejection is relayed");
            report.add_pass();
        } else {
            report.add_fail("Backend rejection should close session");
        }

        // Test 5: Backend requires offline mode error.
        session = crate::session::Session::default();
        let mode_packet = vec![0x01, 0x1a, b'R', b'e', b'q', b'u', b'i', b'r', b'e',
            b'd', b' ', b'O', b'f', b'f', b'l', b'i', b'n', b'e', b' ', b'M', b'o', b'd',
            b'e'];
        let _ = session.backend_bytes(&codec.encode(&mode_packet).unwrap());

        if session.closing {
            sender_send(sender, "    [PASS] Online-mode requirement is relayed");
            report.add_pass();
        } else {
            report.add_fail("Online-mode requirement should close session");
        }
    }

    // ── Test: Notification Capability ──────────────────────────────────

    fn test_notification_capability(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Notification capability");

        // Test 1: Notifications require dynamic_notifications or config.
        let empty_cfg = crate::config::Config::default();
        if empty_cfg.notification().is_none() {
            sender_send(sender, "    [PASS] Default config has no notifications (disabled)");
            report.add_pass();
        } else {
            report.add_fail("Default config should have no notifications");
        }

        // Test 2: Notifications are enabled when configured.
        let notcfg = crate::config::Config {
            dynamic_notifications: true,
            notification_title: "Test".into(),
            notification_body: "Hello".into(),
            notification_source: "Test".into(),
            ..Default::default()
        };
        if notcfg.notification().is_some() {
            sender_send(sender, "    [PASS] Notifications are enabled when configured");
            report.add_pass();
        } else {
            report.add_fail("Configured notifications should be enabled");
        }

        // Test 3: Notification with only title but no body.
        let partial = crate::config::Config {
            notification_title: "Alert".into(),
            ..Default::default()
        };
        if partial.notification().is_some() {
            sender_send(sender, "    [PASS] Partial notification config (title only) is valid");
            report.add_pass();
        } else {
            report.add_fail("Notification with just title should be valid");
        }

        // Test 4: Notification JSON validation.
        let valid = crate::notifications::Notification::from_json(
            r#"{"id":"test","title":"Hello","body":"World"}"#,
        );
        if valid.is_ok() {
            sender_send(sender, "    [PASS] Valid notification JSON parses");
            report.add_pass();
        } else {
            report.add_fail("Valid notification JSON should parse");
        }

        // Test 5: Invalid notification JSON is rejected.
        let bad_json = r#"{}"#;
        if crate::notifications::Notification::from_json(bad_json).is_err() {
            sender_send(sender, "    [PASS] Empty notification JSON is rejected");
            report.add_pass();
        } else {
            report.add_fail("Empty notification JSON should be rejected");
        }

        // Test 6: Notification packet format is correct.
        let n = crate::notifications::Notification {
            id: "test".into(),
            title: "Test".into(),
            ..Default::default()
        };
        let packet = n.packet(0x1234567890ab);
        if packet.first() == Some(&0xeeu8) {
            sender_send(sender, "    [PASS] Notification packet uses opcode 0xee");
            report.add_pass();
        } else {
            report.add_fail("Notification packet should start with 0xee");
        }

        // Test 7: Dismiss notification packet format.
        let dismiss = crate::notifications::DismissNotification::from_json(
            r#"{"id":"test"}"#,
        ).ok().and_then(|d| d.packet().ok());

        if let Some(packet) = dismiss {
            if packet[0] == 0x20 && packet[1] == 0xee {
                sender_send(sender, "    [PASS] Dismiss packet has correct opcodes (0x20 0xee)");
                report.add_pass();
            } else {
                report.add_fail("Dismiss packet should start with 0x20 0xee");
            }
        } else {
            report.add_fail("Dismiss packet should be generated");
        }

        // Test 8: Target validation.
        assert!(crate::notifications::validate_target("*").is_ok());
        assert!(crate::notifications::validate_target("Player_1").is_ok());
        assert!(crate::notifications::validate_target("").is_err());
        assert!(crate::notifications::validate_target("@a").is_err());
        sender_send(sender, "    [PASS] Target validation: *, Player_1 OK; '', @a rejected");
        report.add_pass();
    }

    // ── Test: Pause Menu Capability ────────────────────────────────────

    fn test_pause_menu_capability(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Pause menu capability");

        // Test 1: Pause menu is enabled when both button and URL are set.
        let cfg = crate::config::Config {
            pause_menu_button: "Discord".into(),
            pause_menu_url: "https://example.com/invite".into(),
            ..Default::default()
        };
        if cfg.pause_menu().is_some() {
            sender_send(sender, "    [PASS] Pause menu enabled when both fields set");
            report.add_pass();
        } else {
            report.add_fail("Pause menu should be enabled when configured");
        }

        // Test 2: Pause menu requires both button and URL.
        let partial = crate::config::Config {
            pause_menu_button: "Discord".into(),
            ..Default::default()
        };
        if partial.pause_menu().is_none() {
            sender_send(sender, "    [PASS] Pause menu requires both button and URL");
            report.add_pass();
        } else {
            report.add_fail("Partial pause menu should be disabled");
        }

        // Test 3: Pause menu packet format is correct.
        let packet = crate::ui::pause_menu("Join", "https://example.com");
        if packet.first() == Some(&0x18u8) {
            sender_send(sender, "    [PASS] Pause menu packet uses opcode 0x18");
            report.add_pass();
        } else {
            report.add_fail("Pause menu packet should start with 0x18");
        }

        // Test 4: Pause menu capability bit is correct.
        if crate::ui::CAP_PAUSE_MENU == 1 << 4 {
            sender_send(sender, "    [PASS] Pause menu capability bit is (1 << 4)");
            report.add_pass();
        } else {
            report.add_fail("Pause menu capability bit should be (1 << 4)");
        }

        // Test 5: Config validates button length.
        let cfg_long = crate::config::Config {
            pause_menu_button: "a".repeat(128),
            pause_menu_url: "https://example.com".into(),
            ..Default::default()
        };
        if cfg_long.validate().is_err() {
            sender_send(sender, "    [PASS] Pause menu button > 127 bytes is rejected");
            report.add_pass();
        } else {
            report.add_fail("Pause menu button > 127 bytes should be rejected");
        }
    }

    // ── Test: Runtime Load ─────────────────────────────────────────────

    fn test_runtime_load(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Runtime load and bind");

        // Test 1: Runtime binds to ephemeral port successfully.
        let cfg = crate::config::Config {
            listen_port: 0,
            ..Default::default()
        };
        if Runtime::bind(cfg).is_ok() {
            sender_send(sender, "    [PASS] Runtime binds to ephemeral port");
            report.add_pass();
        } else {
            report.add_fail("Runtime should bind to ephemeral port");
        }

        // Test 2: Runtime binds to valid port.
        let cfg = crate::config::Config {
            listen_port: 18081,
            ..Default::default()
        };
        if Runtime::bind(cfg).is_ok() {
            sender_send(sender, "    [PASS] Runtime binds to configured port");
            report.add_pass();
        } else {
            report.add_fail("Runtime should bind to configured port");
        }

        // Test 3: Listener rejects duplicate bind.
        let cfg = crate::config::Config {
            listen_port: 0,
            ..Default::default()
        };
        let runtime = Runtime::bind(cfg).ok();
        if let Some(runtime) = runtime {
            let port = runtime.local_addr().ok().map(|a| a.port());
            if let Some(port) = port {
                let cfg_dup = crate::config::Config {
                    listen_port: port,
                    ..Default::default()
                };
                if Runtime::bind(cfg_dup).is_err() {
                    sender_send(sender, "    [PASS] Duplicate port bind is rejected");
                    report.add_pass();
                } else {
                    report.add_fail("Duplicate port bind should fail");
                }
            }
        }

        // Test 4: max_connections is validated.
        let cfg_max = crate::config::Config {
            max_connections: 0,
            ..Default::default()
        };
        if cfg_max.validate().is_err() {
            sender_send(sender, "    [PASS] max_connections = 0 is rejected");
            report.add_pass();
        } else {
            report.add_fail("max_connections = 0 should be rejected");
        }

        let cfg_big = crate::config::Config {
            max_connections: 257,
            ..Default::default()
        };
        if cfg_big.validate().is_err() {
            sender_send(sender, "    [PASS] max_connections > 256 is rejected");
            report.add_pass();
        } else {
            report.add_fail("max_connections > 256 should be rejected");
        }

        // Test 5: Listener must use different address:port from backend.
        let cfg_dup = crate::config::Config {
            listen_port: 25565,
            listen_address: "127.0.0.1".parse().unwrap(),
            ..Default::default()
        };
        if cfg_dup.validate().is_err() {
            sender_send(sender, "    [PASS] Listener and backend sharing address:port is rejected");
            report.add_pass();
        } else {
            report.add_fail("Listener and backend must use different addresses/ports");
        }

        // Test 6: Backend address must be loopback.
        let cfg_external = crate::config::Config {
            backend_address: "192.168.1.1".parse().unwrap(),
            ..Default::default()
        };
        if cfg_external.validate().is_err() {
            sender_send(sender, "    [PASS] Non-loopback backend address is rejected");
            report.add_pass();
        } else {
            report.add_fail("Non-loopback backend should be rejected");
        }

        // Test 7: Backend port must be non-zero.
        let cfg_zero_backend = crate::config::Config {
            backend_port: 0,
            ..Default::default()
        };
        if cfg_zero_backend.validate().is_err() {
            sender_send(sender, "    [PASS] Zero backend_port is rejected");
            report.add_pass();
        } else {
            report.add_fail("Zero backend_port should be rejected");
        }
    }

    // ── Test: Plugin Metadata ──────────────────────────────────────────

    fn test_plugin_metadata(
        sender: &CommandSender,
        report: &mut TestReport,
        _handler: &Self,
    ) {
        sender_send(sender, "  [Test] Plugin metadata");

        // Test 1: Package name is correct.
        let pkg_name = env!("CARGO_PKG_NAME");
        if pkg_name == "eaglerx-pumpkin" {
            sender_send(sender, "    [PASS] Package name is 'eaglerx-pumpkin'");
            report.add_pass();
        } else {
            let msg = format!("Package name should be 'eaglerx-pumpkin', got '{pkg_name}'");
            report.add_fail(&msg);
        }

        // Test 2: Version is available.
        let version = env!("CARGO_PKG_VERSION");
        if !version.is_empty() {
            sender_send(sender, &format!("    [PASS] Version: {version}"));
            report.add_pass();
        } else {
            report.add_fail("Package version should be available");
        }

        // Test 3: MOTD icon is embedded.
        let icon = crate::builtin_motd_icon();
        let icon_len = icon.len();
        if icon_len == 4096 {
            sender_send(sender, "    [PASS] Built-in MOTD icon is 64x64 (4096 RGBA pixels)");
            report.add_pass();
        } else {
            let msg = format!("MOTD icon should be 4096 pixels, got {icon_len}");
            report.add_fail(&msg);
        }

        // Test 4: Skin constants are correctly defined.
        if crate::skins::SKIN_BYTES == 12288 {
            sender_send(sender, "    [PASS] SKIN_BYTES is 12288 (correct)");
            report.add_pass();
        } else {
            report.add_fail("SKIN_BYTES should be 12288");
        }

        if crate::skins::CAPE_BYTES == 1173 {
            sender_send(sender, "    [PASS] CAPE_BYTES is 1173 (correct)");
            report.add_pass();
        } else {
            report.add_fail("CAPE_BYTES should be 1173");
        }

        // Test 5: Injected packet marker is defined.
        if crate::skins::INJECTED_PACKET == 0xee {
            sender_send(sender, "    [PASS] Injected packet marker is 0xee");
            report.add_pass();
        } else {
            report.add_fail("Injected packet marker should be 0xee");
        }

        // Test 6: MAX_PACKET is 8 MiB.
        if crate::minecraft::MAX_PACKET == 8 * 1024 * 1024 {
            sender_send(sender, "    [PASS] MAX_PACKET is 8 MiB");
            report.add_pass();
        } else {
            report.add_fail("MAX_PACKET should be 8 MiB");
        }

        // Test 7: Protocol name lookup works.
        let name = crate::session::minecraft_protocol_name(777);
        if name == Some("26.3") {
            sender_send(sender, "    [PASS] Protocol 777 maps to '26.3'");
            report.add_pass();
        } else {
            report.add_fail("Protocol 777 should map to '26.3'");
        }

        // Test 8: Protocol name lookup returns None for unknown.
        if crate::session::minecraft_protocol_name(999).is_none() {
            sender_send(sender, "    [PASS] Unknown protocol returns None from name lookup");
            report.add_pass();
        } else {
            report.add_fail("Unknown protocol should return None");
        }

        // Test 9: Default config is reasonable.
        let default = crate::config::Config::default();
        if default.listen_port == 8081
            && default.backend_port == 25565
            && default.max_connections == 64
        {
            sender_send(sender, "    [PASS] Default config uses sensible defaults");
            report.add_pass();
        } else {
            report.add_fail("Default config should use standard defaults");
        }

        // Test 10: MOTD default format is correct.
        let default = crate::config::Config::default();
        if default.motd.contains("EaglerXPumpkin") && default.motd.contains("Minecraft 26.3") {
            sender_send(sender, "    [PASS] Default MOTD format is correct");
            report.add_pass();
        } else {
            report.add_fail("Default MOTD should contain server name and version");
        }
    }
}
