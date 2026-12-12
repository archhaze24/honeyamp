//! Static completions so pressing Tab never starts a player process.

use clap::{CommandFactory, ValueEnum};
use honeyamp_core::command;

use super::Cli;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(super) enum Shell {
    Bash,
    Zsh,
    Fish,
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
        };
        template
            .replace("@commands@", &commands)
            .replace("@player@", &player)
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
complete -c honeyamp -n '__honeyamp_at completions' -a '@shells@'
"#;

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
                source <(printf '%s' "$SCRIPT")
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
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "goto-playing", "{shell:?}: {output:?}");
        }
    }
}
