//! Register a single command tree and apply permissions at its executable nodes.
use crate::{info_command, reload_command, runtime::Runtime, test_command};
use pumpkin_plugin_api::{
    Context,
    command::Command,
    permission::{Permission, PermissionDefault, PermissionLevel},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

const ROOT_PERMISSION: &str = "eaglerx-pumpkin:command";

pub fn register(
    context: &Context,
    runtime: Arc<Mutex<Option<Runtime>>>,
    path: PathBuf,
) -> Result<(), String> {
    for (node, description, default) in [
        (
            ROOT_PERMISSION,
            "Access the EaglerXPumpkin command tree",
            PermissionDefault::Allow,
        ),
        (
            info_command::PERMISSION,
            "View EaglerXPumpkin server information",
            PermissionDefault::Op(PermissionLevel::One),
        ),
        (
            test_command::PERMISSION,
            "Run EaglerXPumpkin gateway diagnostics",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
        (
            reload_command::PERMISSION,
            "Reload EaglerXPumpkin configuration",
            PermissionDefault::Op(PermissionLevel::Two),
        ),
    ] {
        if let Err(error) = context.register_permission(&Permission {
            node: node.into(),
            description: description.into(),
            default,
            children: vec![],
        }) && !error.to_ascii_lowercase().contains("already registered")
        {
            return Err(format!("permission registration failed: {error}"));
        }
    }
    let command = Command::new(
        &["eaglerxpumpkin".into()],
        "EaglerXPumpkin gateway commands",
    )
    .then(info_command::node(Arc::clone(&runtime)))
    .then(test_command::node())
    .then(reload_command::node(runtime, path));
    context.register_command(command, ROOT_PERMISSION);
    Ok(())
}
