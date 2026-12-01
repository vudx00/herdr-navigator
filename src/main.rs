use std::{
    env,
    process::{self, Command},
};

mod actions;
mod app;
mod config;
mod frecency;
mod herdr;
mod history;
mod integrations;
mod keymap;
mod matcher;
mod model;
mod navigation;
#[cfg(test)]
#[path = "navigation/test_support.rs"]
mod navigation_test_support;
mod paths;
// N10 consumes the shared reducer in production. N11 will consume the merged
// projection and the descriptor fields that are fixture-only for now.
#[allow(dead_code)]
mod picker;
mod sources;
mod theme;
mod tui;
mod update;

use app::App;
use config::Config;
use herdr::herdr_bin;
use theme::Theme;
use tui::tui_loop;

const USAGE_LINE: &str =
    "usage: herdr-navigator <open|open-side|jump-back|ui [--side] [--merged]|list [--json] [--source <name>]|history list|history remove RECORD_ID>";

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Help,
    Version,
    Open,
    OpenSide,
    JumpBack,
    Ui {
        side: bool,
        merged: bool,
    },
    List {
        json: bool,
        source: Option<model::Source>,
    },
}

#[derive(Debug, PartialEq, Eq)]
struct CliError {
    message: String,
    exit_code: i32,
}

fn parse_source_arg(name: &str) -> Result<model::Source, CliError> {
    model::Source::from_config(name).ok_or_else(|| CliError {
        message: format!(
            "unknown source `{name}` (expected one of: workspace, project, zoxide, root, agent, server, session, quick, plugin)"
        ),
        exit_code: 2,
    })
}

fn parse_args<I, S>(args: I) -> Result<CliCommand, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    let Some(first) = iter.next() else {
        return Err(CliError {
            message: USAGE_LINE.into(),
            exit_code: 2,
        });
    };
    match first.as_ref() {
        "--help" | "-h" | "help" => Ok(CliCommand::Help),
        "--version" | "-V" => Ok(CliCommand::Version),
        "open" => {
            if let Some(extra) = iter.next() {
                return Err(CliError {
                    message: format!("unexpected argument `{}`\n{USAGE_LINE}", extra.as_ref()),
                    exit_code: 2,
                });
            }
            Ok(CliCommand::Open)
        }
        "open-side" => {
            if let Some(extra) = iter.next() {
                return Err(CliError {
                    message: format!("unexpected argument `{}`\n{USAGE_LINE}", extra.as_ref()),
                    exit_code: 2,
                });
            }
            Ok(CliCommand::OpenSide)
        }
        "jump-back" => {
            if let Some(extra) = iter.next() {
                return Err(CliError {
                    message: format!("unexpected argument `{}`\n{USAGE_LINE}", extra.as_ref()),
                    exit_code: 2,
                });
            }
            Ok(CliCommand::JumpBack)
        }
        "ui" => {
            let mut side = false;
            let mut merged = false;
            for arg in iter {
                match arg.as_ref() {
                    "--side" => side = true,
                    "--merged" => merged = true,
                    "--help" | "-h" => return Ok(CliCommand::Help),
                    other => {
                        return Err(CliError {
                            message: format!("unknown flag for `ui`: {other}\n{USAGE_LINE}"),
                            exit_code: 2,
                        });
                    }
                }
            }
            Ok(CliCommand::Ui { side, merged })
        }
        "list" => {
            let mut json = false;
            let mut source = None;
            while let Some(arg) = iter.next() {
                let arg = arg.as_ref();
                match arg {
                    "--json" => json = true,
                    "--help" | "-h" => return Ok(CliCommand::Help),
                    "--source" => {
                        let Some(name) = iter.next() else {
                            return Err(CliError {
                                message: format!("missing value for `--source`\n{USAGE_LINE}"),
                                exit_code: 2,
                            });
                        };
                        source = Some(parse_source_arg(name.as_ref())?);
                    }
                    _ if arg.starts_with("--source=") => {
                        let name = &arg["--source=".len()..];
                        source = Some(parse_source_arg(name)?);
                    }
                    other => {
                        return Err(CliError {
                            message: format!("unknown flag for `list`: {other}\n{USAGE_LINE}"),
                            exit_code: 2,
                        });
                    }
                }
            }
            Ok(CliCommand::List { json, source })
        }
        _ => Err(CliError {
            message: USAGE_LINE.into(),
            exit_code: 2,
        }),
    }
}

fn print_usage() {
    println!(
        "\
herdr-navigator - workspace, project, agent, and session navigator for Herdr

{USAGE_LINE}

Subcommands:
  open                       Open the modal navigator picker
  open-side                  Toggle the side navigator pane
  jump-back                  Jump back to the previous workspace
  ui [--side] [--merged]     Run the interactive picker UI
  list [--json] [--source <name>]
                             List discovered entries
  history list               Print recorded navigation history as JSON
  history remove RECORD_ID   Remove a navigation history record

Flags:
  -h, --help                 Show this help message and exit
  -V, --version              Show version information and exit"
    );
}

fn main() {
    // Maintenance must not load App/config, capture a route, or invoke Herdr.
    if env::args().nth(1).as_deref() == Some("history") {
        history_command();
        return;
    }
    let command = match parse_args(env::args().skip(1)) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("{}", err.message);
            process::exit(err.exit_code);
        }
    };
    match command {
        CliCommand::Help => {
            print_usage();
            return;
        }
        CliCommand::Version => {
            println!("herdr-navigator {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {}
    }
    let _ = herdr::invocation();
    match command {
        CliCommand::Open => open_picker(),
        CliCommand::OpenSide => open_side_picker(),
        CliCommand::JumpBack => jump_back(),
        CliCommand::Ui { side, merged } => run_ui(side, merged),
        CliCommand::List { json, source } => debug_list(json, source),
        CliCommand::Help | CliCommand::Version => unreachable!(),
    }
}

fn history_command() {
    let args: Vec<_> = env::args().skip(2).collect();
    if !matches!(args.as_slice(), [command] if command == "list")
        && !matches!(args.as_slice(), [command, _] if command == "remove")
    {
        eprintln!("usage: herdr-navigator history <list|remove RECORD_ID>");
        process::exit(2);
    }
    let mut store = history::Store::open(paths::plugin_config_dir());
    let result = match args.as_slice() {
        [command] if command == "list" => store.records().and_then(|records| {
            serde_json::to_string_pretty(&records)
                .map(|json| println!("{json}"))
                .map_err(|e| e.to_string())
        }),
        [_, id] => store.remove(id),
        _ => unreachable!(),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        process::exit(1);
    }
}

// Must match the side pane `title` in herdr-plugin.toml; Herdr exposes it as a
// label in `pane list`.
const SIDE_PANE_LABEL: &str = "Navigator Side";

enum SideDecision {
    Open,
    Focus(String),
    Close(String),
}

fn pane_in_focused_workspace<'a>(
    pane_json: &'a serde_json::Value,
    label: &str,
) -> Option<(&'a serde_json::Value, &'a serde_json::Value)> {
    let panes = pane_json
        .pointer("/result/panes")
        .and_then(|v| v.as_array())?;
    let focused = panes
        .iter()
        .find(|p| p.get("focused").and_then(|v| v.as_bool()) == Some(true))?;
    let workspace = focused.get("workspace_id").and_then(|v| v.as_str())?;
    let target = panes.iter().find(|p| {
        p.get("label").and_then(|v| v.as_str()) == Some(label)
            && p.get("workspace_id").and_then(|v| v.as_str()) == Some(workspace)
    })?;
    Some((focused, target))
}

fn open_picker() -> ! {
    // Popup panes receive terminal input before Herdr evaluates global direct
    // bindings, so Navigator owns Alt-J/Alt-K even when they focus host panes.
    open_plugin_pane("picker", &[])
}

// Launch-or-focus, toggle on repeat — same UX as herdr-file-viewer's side pane,
// scoped to the focused workspace. Any parse failure degrades to Open.
fn side_pane_decision(pane_json: &serde_json::Value) -> SideDecision {
    let Some((focused, side)) = pane_in_focused_workspace(pane_json, SIDE_PANE_LABEL) else {
        return SideDecision::Open;
    };
    let Some(id) = side.get("pane_id").and_then(|v| v.as_str()) else {
        return SideDecision::Open;
    };
    if focused.get("pane_id").and_then(|v| v.as_str()) == Some(id) {
        SideDecision::Close(id.into())
    } else {
        SideDecision::Focus(id.into())
    }
}

fn open_side_picker() -> ! {
    let json = herdr::herdr_json(["pane", "list"]).unwrap_or(serde_json::Value::Null);
    match side_pane_decision(&json) {
        SideDecision::Open => open_plugin_pane(
            "picker-side",
            &["--placement", "split", "--direction", "right", "--focus"],
        ),
        SideDecision::Focus(id) => run_plugin_pane_cmd("focus", &id),
        SideDecision::Close(id) => run_plugin_pane_cmd("close", &id),
    }
}

fn open_plugin_pane(entrypoint: &str, extra: &[&str]) -> ! {
    let plugin = env::var("HERDR_PLUGIN_ID").unwrap_or_else(|_| "herdr-navigator".into());
    let status = Command::new(herdr_bin())
        .args([
            "plugin",
            "pane",
            "open",
            "--plugin",
            &plugin,
            "--entrypoint",
            entrypoint,
        ])
        .args(extra)
        .status();
    match status {
        Ok(s) => process::exit(s.code().unwrap_or(0)),
        Err(e) => {
            eprintln!("failed to open picker pane: {e}");
            process::exit(1);
        }
    }
}

fn run_plugin_pane_cmd(cmd: &str, pane_id: &str) -> ! {
    let status = Command::new(herdr_bin())
        .args(["plugin", "pane", cmd, pane_id])
        .status();
    process::exit(status.ok().and_then(|s| s.code()).unwrap_or(1));
}

fn jump_back() -> ! {
    let config = Config::load();
    match app::jump_back(&config) {
        Ok(label) => {
            herdr::notify_done(&format!("Jumped back to {label}"), &config.notifications);
            process::exit(0);
        }
        Err(error) => {
            herdr::notify_error(&format!("Jump back failed: {error}"), &config.notifications);
            eprintln!("jump back failed: {error}");
            process::exit(1);
        }
    }
}

fn run_ui(persist: bool, merged: bool) -> ! {
    let mut config = Config::load();
    if merged {
        config.picker.presentation = config::Presentation::Merged;
    }
    let check_updates = config.picker.check_updates;
    let theme = Theme::load(config.theme.inherit_herdr);
    let mut app = App::new(config, theme);
    app.refresh();
    let update_check = check_updates.then(update::check_in_background);

    if let Err(e) = tui_loop(&mut app, persist, update_check) {
        eprintln!("Navigator error: {e}");
        process::exit(1);
    }
    process::exit(0);
}

#[derive(serde::Serialize)]
struct ListEntryJson<'a> {
    source: &'a str,
    title: &'a str,
    subtitle: &'a str,
    path: Option<String>,
    status: Option<&'a str>,
    key: String,
}

fn entry_public_key(entry: &model::Entry) -> String {
    match entry.key() {
        model::EntryIdentity::Machine(_) => format!("machine:{}", entry.title),
        model::EntryIdentity::Live(target) => {
            let kind = match target.identity().kind() {
                model::ObjectKind::Workspace => "workspace",
                model::ObjectKind::Tab => "tab",
                model::ObjectKind::Pane => "pane",
            };
            format!("{kind}:{}", target.identity().id())
        }
        model::EntryIdentity::Provider {
            provider,
            item,
            action,
            ..
        } => {
            let (namespace, id) = provider.preference_parts();
            format!("{namespace}:{id}:{item}:{action}")
        }
    }
}

fn debug_list(json: bool, source_filter: Option<model::Source>) {
    let mut app = App::new(Config::load(), Theme::load(true));
    app.refresh();
    let entries = app
        .entries
        .iter()
        .filter(|e| source_filter.is_none_or(|source| e.source == source));
    if json {
        let rows: Vec<_> = entries
            .map(|e| ListEntryJson {
                source: e.source_name(),
                title: &e.title,
                subtitle: &e.subtitle,
                path: e.path.as_ref().map(|p| p.text()),
                status: e.agent.as_ref().map(|a| a.status.as_str()),
                key: entry_public_key(e),
            })
            .collect();
        match serde_json::to_string_pretty(&rows) {
            Ok(output) => println!("{output}"),
            Err(err) => {
                eprintln!("failed to serialize entries: {err}");
                process::exit(1);
            }
        }
        return;
    }
    for e in entries {
        println!("{}\t{}\t{}", e.source_name(), e.title, e.path_text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(id: &str, ws: &str, label: Option<&str>, focused: bool) -> serde_json::Value {
        let mut p = serde_json::json!({"pane_id": id, "workspace_id": ws, "focused": focused});
        if let Some(label) = label {
            p["label"] = label.into();
        }
        p
    }

    fn pane_list(panes: Vec<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({"id": "cli:pane:list", "result": {"type": "pane_list", "panes": panes}})
    }

    #[test]
    fn main_picker_uses_full_size_modal_popup() {
        let manifest = include_str!("../herdr-plugin.toml")
            .parse::<toml::Value>()
            .expect("valid plugin manifest");
        assert_eq!(
            manifest["min_herdr_version"].as_str(),
            Some("0.7.4"),
            "popup plugin panes require Herdr 0.7.4+"
        );
        let picker = manifest["panes"]
            .as_array()
            .and_then(|panes| {
                panes
                    .iter()
                    .find(|pane| pane["id"].as_str() == Some("picker"))
            })
            .expect("picker pane");
        assert_eq!(picker["placement"].as_str(), Some("popup"));
        assert_eq!(picker["width"].as_str(), Some("100%"));
        assert_eq!(picker["height"].as_str(), Some("100%"));
    }

    #[test]
    fn side_pane_toggles_open_focus_close() {
        let no_side = pane_list(vec![pane("w1:p1", "w1", None, true)]);
        assert!(matches!(side_pane_decision(&no_side), SideDecision::Open));

        let unfocused_side = pane_list(vec![
            pane("w1:p1", "w1", None, true),
            pane("w1:p2", "w1", Some(SIDE_PANE_LABEL), false),
        ]);
        assert!(
            matches!(side_pane_decision(&unfocused_side), SideDecision::Focus(id) if id == "w1:p2")
        );

        let focused_side = pane_list(vec![
            pane("w1:p1", "w1", None, false),
            pane("w1:p2", "w1", Some(SIDE_PANE_LABEL), true),
        ]);
        assert!(
            matches!(side_pane_decision(&focused_side), SideDecision::Close(id) if id == "w1:p2")
        );

        let other_workspace = pane_list(vec![
            pane("w1:p1", "w1", None, true),
            pane("w2:p2", "w2", Some(SIDE_PANE_LABEL), false),
        ]);
        assert!(matches!(
            side_pane_decision(&other_workspace),
            SideDecision::Open
        ));

        assert!(matches!(
            side_pane_decision(&serde_json::Value::Null),
            SideDecision::Open
        ));
    }

    #[test]
    fn parses_help_and_version_flags() {
        for flag in ["--help", "-h", "help"] {
            assert_eq!(parse_args([flag]), Ok(CliCommand::Help));
        }
        for flag in ["--version", "-V"] {
            assert_eq!(parse_args([flag]), Ok(CliCommand::Version));
        }
    }

    #[test]
    fn parses_list_json_and_source_filter() {
        assert_eq!(
            parse_args(["list"]),
            Ok(CliCommand::List {
                json: false,
                source: None,
            })
        );
        assert_eq!(
            parse_args(["list", "--json", "--source", "Agent"]),
            Ok(CliCommand::List {
                json: true,
                source: Some(model::Source::Agent),
            })
        );
        assert_eq!(
            parse_args(["list", "--source=ZOXIDE", "--json"]),
            Ok(CliCommand::List {
                json: true,
                source: Some(model::Source::Zoxide),
            })
        );
    }

    #[test]
    fn unknown_list_source_returns_exit_code_2() {
        let err = parse_args(["list", "--source", "nonexistent"]).unwrap_err();
        assert_eq!(err.exit_code, 2);
        assert!(err.message.contains("unknown source"));

        let missing = parse_args(["list", "--source"]).unwrap_err();
        assert_eq!(missing.exit_code, 2);
    }

    #[test]
    fn parses_ui_side_and_merged_flags() {
        assert_eq!(
            parse_args(["ui"]),
            Ok(CliCommand::Ui {
                side: false,
                merged: false,
            })
        );
        assert_eq!(
            parse_args(["ui", "--side"]),
            Ok(CliCommand::Ui {
                side: true,
                merged: false,
            })
        );
        assert_eq!(
            parse_args(["ui", "--merged"]),
            Ok(CliCommand::Ui {
                side: false,
                merged: true,
            })
        );
        assert_eq!(
            parse_args(["ui", "--side", "--merged"]),
            Ok(CliCommand::Ui {
                side: true,
                merged: true,
            })
        );
        assert_eq!(
            parse_args(["ui", "--merged", "--side"]),
            Ok(CliCommand::Ui {
                side: true,
                merged: true,
            })
        );
    }
}
