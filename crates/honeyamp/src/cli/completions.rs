//! Static completions so pressing Tab never starts a player process.

use clap::{CommandFactory, ValueEnum};
use honeyamp_core::command;

use super::Cli;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(super) enum Shell {
    Bash,
    Zsh,
    Fish,
    Fig,
}

fn fig(cli: &clap::Command, formats: &str) -> String {
    use serde_json::json;

    let describe = |cmd: &clap::Command| {
        let options = cmd
            .get_arguments()
            .filter(|arg| !arg.is_positional())
            .map(|arg| {
                let names = arg
                    .get_short()
                    .map(|s| format!("-{s}"))
                    .into_iter()
                    .chain(arg.get_long().map(|s| format!("--{s}")))
                    .collect::<Vec<_>>();
                json!({"name": names, "description": arg.get_help().map(|text| text.to_string()).unwrap_or_default()})
            })
            .collect::<Vec<_>>();
        json!({"name": cmd.get_name(), "description": cmd.get_about().map(|text| text.to_string()).unwrap_or_default(), "options": options})
    };
    let mut root = describe(cli);
    let player = command::commands()
        .iter()
        .map(|spec| {
            let args = spec
                .args
                .iter()
                .map(|arg| {
                    let mut item = json!({"name": arg.name, "isOptional": arg.optional});
                    let choices = arg
                        .forms
                        .split('|')
                        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
                        .collect::<Vec<_>>();
                    if !choices.is_empty() {
                        item["suggestions"] = json!(choices);
                    }
                    item
                })
                .collect::<Vec<_>>();
            json!({"name": spec.name, "description": spec.description, "args": args})
        })
        .collect::<Vec<_>>();
    let mut children = Vec::new();
    for cmd in cli.get_subcommands() {
        let mut child = describe(cmd);
        match cmd.get_name() {
            "cmd" => child["subcommands"] = json!(player),
            "api" => {
                child["args"] = json!([
                    {"name":"method","suggestions":crate::api::METHODS},
                    {"name":"params","isOptional":true}
                ])
            }
            "completions" => {
                child["args"] = json!({"name":"format","suggestions":formats.split_whitespace().collect::<Vec<_>>()})
            }
            "volume-up" | "volume-down" => child["args"] = json!({"name":"step","isOptional":true}),
            _ => {}
        }
        children.push(child);
    }
    root["subcommands"] = json!(children);
    serde_json::to_string_pretty(&root).expect("JSON value")
}

impl Shell {
    pub(super) fn script(self) -> String {
        let mut cli = Cli::command();
        cli.build();
        let commands = cli.get_subcommands().map(|cmd| cmd.get_name()).collect::<Vec<_>>().join(" ");
        let player = command::commands().iter().map(|cmd| cmd.name).collect::<Vec<_>>().join(" ");
        let shells = Self::value_variants()
            .iter()
            .filter_map(Self::to_possible_value)
            .map(|value| value.get_name().to_owned())
            .collect::<Vec<_>>()
            .join(" ");
        let cmd = cli.find_subcommand("cmd").expect("cmd subcommand");
        let template = match self {
            Self::Bash => format!("{BASH_START}{CANDIDATES}{BASH_END}"),
            Self::Zsh => format!("{ZSH_START}{CANDIDATES}{ZSH_END}"),
            Self::Fish => FISH.to_string(),
            Self::Fig => return fig(&cli, &shells),
        };
        template
            .replace("@commands@", &commands)
            .replace("@player@", &player)
            .replace("@methods@", &crate::api::METHODS.join(" "))
            .replace("@shells@", &shells)
            .replace("@options@", &self.options(&cli))
            .replace("@cmd_options@", &self.options(cmd))
    }

    fn options(self, command: &clap::Command) -> String {
        let mut options = Vec::new();
        for arg in command.get_arguments() {
            if let Some(short) = arg.get_short() {
                options.push(match self {
                    Self::Fish => format!("-s {short}"),
                    _ => format!("-{short}"),
                });
            }
            if let Some(long) = arg.get_long() {
                options.push(match self {
                    Self::Fish => format!("-l {long}"),
                    _ => format!("--{long}"),
                });
            }
        }
        options.join(" ")
    }
}

const BASH_START: &str = r#"_honeyamp() {
    COMPREPLY=()
    set -- "${COMP_WORDS[@]:1:COMP_CWORD-1}"
"#;

const ZSH_START: &str = r#"#compdef honeyamp
_honeyamp() {
    set -- "${(@)words[2,CURRENT-1]}"
"#;

// All options before the first positional are switches. After the first player
// command, even a word such as "-w" is part of that command's arguments.
const CANDIDATES: &str = r#"    local word context=root
    local -a candidates
    for word in "$@"; do
        case "$word" in
            -*) continue ;;
        esac
        [[ $context == root ]] || return 1
        context=$word
    done
    case "$context" in
        root) candidates=(@commands@ @options@) ;;
        help) candidates=(@commands@) ;;
        cmd) candidates=(@player@ @cmd_options@) ;;
        api) candidates=(@methods@) ;;
        completions) candidates=(@shells@) ;;
        *) return 1 ;;
    esac
"#;

const BASH_END: &str = r#"    COMPREPLY=( $(compgen -W "${candidates[*]}" -- "${COMP_WORDS[COMP_CWORD]}") )
}
complete -F _honeyamp honeyamp
"#;

const ZSH_END: &str = r#"    compadd -- "${candidates[@]}"
}
if [[ ${funcstack[1]-} == _honeyamp ]]; then
    _honeyamp "$@"
else
    compdef _honeyamp honeyamp
fi
"#;

const FISH: &str = r#"function __honeyamp_at
    set -l words (commandline -opc)
    set -l context root
    for word in $words[2..]
        string match -q -- '-*' $word; and continue
        test "$context" = root; or return 1
        set context $word
    end
    test "$context" = "$argv[1]"
end
complete -c honeyamp -f
complete -c honeyamp -n '__honeyamp_at root; or __honeyamp_at help' -a '@commands@'
complete -c honeyamp -n '__honeyamp_at root' @options@
complete -c honeyamp -n '__honeyamp_at cmd' @cmd_options@
complete -c honeyamp -n '__honeyamp_at cmd' -a '@player@'
complete -c honeyamp -n '__honeyamp_at api' -a '@methods@'
complete -c honeyamp -n '__honeyamp_at completions' -a '@shells@'
"#;

#[cfg(test)]
#[test]
fn fig_includes_described_player_commands_and_options() {
    let root: serde_json::Value = serde_json::from_str(&Shell::Fig.script()).unwrap();
    assert_eq!(root["name"], "honeyamp");
    let api = root["subcommands"].as_array().unwrap().iter().find(|v| v["name"] == "api").unwrap();
    assert_eq!(api["args"][0]["suggestions"], serde_json::json!(crate::api::METHODS));
    assert_eq!(api["args"][1]["isOptional"], true);
    let cmd = root["subcommands"].as_array().unwrap().iter().find(|v| v["name"] == "cmd").unwrap();
    assert!(cmd["options"].as_array().unwrap().iter().any(|v| v["name"] == serde_json::json!(["-w", "--show-window"])));
    for (spec, item) in command::commands().iter().zip(cmd["subcommands"].as_array().unwrap()) {
        assert_eq!(item["name"], spec.name);
        assert_eq!(item["description"], spec.description);
    }
    assert_eq!(cmd["subcommands"].as_array().unwrap().len(), command::commands().len());
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn installed_shells_complete_the_current_word() {
        for (shell, args, probe) in [
            (
                Shell::Bash,
                "--norc",
                r#"
                eval "$SCRIPT" || exit 1
                COMP_WORDS=(honeyamp --demo cmd -w goto-p)
                COMP_CWORD=4
                _honeyamp
                printf '%s\n' "${COMPREPLY[@]}"
                "#,
            ),
            (
                Shell::Zsh,
                "-f",
                r#"
                autoload -Uz compinit
                compinit -i -D
                source <(printf '%s' "$SCRIPT")
                words=(honeyamp --demo cmd -w goto-p)
                CURRENT=5
                compadd() { print -l -- "$@" | grep '^goto-p' }
                "${_comps[honeyamp]}"
                "#,
            ),
            (
                Shell::Fish,
                "--no-config",
                r#"
                printf '%s' "$SCRIPT" | source
                complete -C 'honeyamp --demo cmd -w goto-p'
                "#,
            ),
        ] {
            let name = shell.to_possible_value().unwrap();
            let result = std::process::Command::new(name.get_name())
                .args([args, "-c", probe])
                .env("SCRIPT", shell.script())
                .output();
            if matches!(&result, Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
                continue;
            }
            let output = result.unwrap();
            assert!(output.status.success(), "{shell:?}: {output:?}");
            let words = String::from_utf8_lossy(&output.stdout);
            let mut candidates: Vec<_> = words.split_whitespace().collect();
            candidates.sort_unstable();
            assert_eq!(candidates, ["goto-playing", "goto-playing-track"], "{shell:?}: {output:?}");
        }
    }
}
