use clap::{Arg, Command as ClapCommand, CommandFactory};
use serde_json::{Map, Value};

use crate::Error;
use crate::command::Arguments;
use crate::output::Reply;

pub(crate) fn run(filter: Option<&str>) -> Result<Reply, Error> {
    let mut root = Arguments::command();
    root.build();
    let globals = root
        .get_arguments()
        .filter(|argument| argument.is_global_set())
        .map(describe_argument)
        .collect::<Vec<_>>();
    let commands = root
        .get_subcommands()
        .filter(|command| visible(command.get_name()))
        .map(|command| describe_command(command, &globals))
        .collect::<Vec<_>>();
    let value = match filter {
        Some(name) => commands
            .iter()
            .find(|command| command.get("name").and_then(Value::as_str) == Some(name))
            .cloned()
            .ok_or_else(|| {
                Error::invalid(format!(
                    "unknown command `{name}`; run grana schema to list commands"
                ))
            })?,
        None => {
            let mut map = Map::new();
            map.insert(
                "name".to_string(),
                Value::String(root.get_name().to_string()),
            );
            map.insert(
                "version".to_string(),
                Value::String(env!("CARGO_PKG_VERSION").to_string()),
            );
            if let Some(about) = root.get_about() {
                map.insert("about".to_string(), Value::String(about.to_string()));
            }
            map.insert(
                "output".to_string(),
                serde_json::json!({
                    "text": "concise plain lines by default for direct reading; diagnostics go to stderr",
                    "json": "pass --json for one compact object on stdout; success sets ok=true, failure sets ok=false with error.code and error.message",
                    "exit_codes": {
                        "0": "success",
                        "1": "failure",
                        "2": "usage",
                    },
                }),
            );
            map.insert("commands".to_string(), Value::Array(commands));
            Value::Object(map)
        }
    };
    let text = serde_json::to_string(&value)?;
    Reply::new(format!("{text}\n"), value)
}

fn visible(name: &str) -> bool {
    name != "help"
}

fn visible_argument(argument: &Arg) -> bool {
    !matches!(argument.get_id().as_str(), "help" | "version")
}

fn describe_command(command: &ClapCommand, globals: &[Value]) -> Value {
    let mut map = Map::new();
    map.insert(
        "name".to_string(),
        Value::String(command.get_name().to_string()),
    );
    if let Some(about) = command.get_about() {
        map.insert("about".to_string(), Value::String(about.to_string()));
    }
    let mut arguments = globals.to_vec();
    for argument in command
        .get_arguments()
        .filter(|argument| !argument.is_hide_set() && visible_argument(argument))
    {
        let described = describe_argument(argument);
        let name = described
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let duplicate = globals
            .iter()
            .any(|global| global.get("name").and_then(Value::as_str) == Some(name));
        if !duplicate {
            arguments.push(described);
        }
    }
    map.insert("arguments".to_string(), Value::Array(arguments));
    let subcommands = command
        .get_subcommands()
        .filter(|subcommand| !subcommand.is_hide_set() && visible(subcommand.get_name()))
        .map(|subcommand| describe_command(subcommand, globals))
        .collect::<Vec<_>>();
    if !subcommands.is_empty() {
        map.insert("subcommands".to_string(), Value::Array(subcommands));
    }
    Value::Object(map)
}

fn describe_argument(argument: &Arg) -> Value {
    let mut map = Map::new();
    map.insert(
        "name".to_string(),
        Value::String(argument.get_id().as_str().to_string()),
    );
    map.insert(
        "kind".to_string(),
        Value::String(
            if argument.is_positional() {
                "positional"
            } else {
                "option"
            }
            .to_string(),
        ),
    );
    if let Some(long) = argument.get_long() {
        map.insert("long".to_string(), Value::String(format!("--{long}")));
    }
    if let Some(short) = argument.get_short() {
        map.insert("short".to_string(), Value::String(format!("-{short}")));
    }
    let takes_value = argument.get_action().takes_values();
    map.insert("takes_value".to_string(), Value::Bool(takes_value));
    map.insert(
        "required".to_string(),
        Value::Bool(argument.is_required_set()),
    );
    if argument.is_global_set() {
        map.insert("global".to_string(), Value::Bool(true));
    }
    if takes_value {
        if let Some(first) = argument.get_value_names().and_then(|names| names.first()) {
            map.insert("value_name".to_string(), Value::String(first.to_string()));
        }
        let possible = argument
            .get_possible_values()
            .into_iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| Value::String(value.get_name().to_string()))
            .collect::<Vec<_>>();
        if !possible.is_empty() {
            map.insert("possible_values".to_string(), Value::Array(possible));
        }
        if let Some(default) = argument.get_default_values().first() {
            map.insert(
                "default".to_string(),
                Value::String(default.to_string_lossy().to_string()),
            );
        }
    }
    if let Some(index) = argument.get_index() {
        map.insert("index".to_string(), Value::from(index));
    }
    if let Some(help) = argument.get_help() {
        map.insert("help".to_string(), Value::String(help.to_string()));
    }
    Value::Object(map)
}
