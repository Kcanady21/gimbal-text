// SPDX-License-Identifier: GPL-3.0-or-later
//! The command registry: the one catalogue of named actions.
//!
//! Nothing here performs an action. Menus, buttons and shortcuts build an
//! [`Invocation`] and validate it here; the UI's dispatcher does the work.
//! M1a's catalogue is deliberately small; M2's keybinding editor reads the
//! same list, and every later feature adds its command here first.

use std::fmt;

/// Something that can call a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Ui,
    Hotkey,
}

impl Caller {
    pub fn as_str(self) -> &'static str {
        match self {
            Caller::Ui => "Ui",
            Caller::Hotkey => "Hotkey",
        }
    }
}

impl fmt::Display for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The type and bounds of one argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgKind {
    /// An integer in an inclusive range.
    Number {
        min: i64,
        max: i64,
    },
    /// A non-empty string.
    Text,
    Bool,
    /// One of a fixed list, matched exactly.
    Choice(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    pub required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub args: &'static [ArgSpec],
}

/// Every command M1a knows. The UI may only call these.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "app.quit",
        summary: "Quit Gimbal Text.",
        args: &[],
    },
    CommandSpec {
        name: "window.new",
        summary: "Open a new window.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-up",
        summary: "Increase the interface scale by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-down",
        summary: "Decrease the interface scale by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-reset",
        summary: "Reset the interface scale to 1.00.",
        args: &[],
    },
];

pub fn spec(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|command| command.name == name)
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    Number(i64),
    Text(String),
    Bool(bool),
}

impl fmt::Display for ArgValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgValue::Number(value) => write!(f, "{value}"),
            ArgValue::Text(value) => f.write_str(value),
            ArgValue::Bool(value) => write!(f, "{value}"),
        }
    }
}

/// One call: a command name and its arguments, in the order given.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Invocation {
    name: String,
    args: Vec<(String, ArgValue)>,
}

impl Invocation {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, name: &str, value: impl Into<ArgValue>) -> Self {
        self.args.push((name.to_string(), value.into()));
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn args(&self) -> &[(String, ArgValue)] {
        &self.args
    }

    /// One argument's value, if present.
    pub fn get(&self, name: &str) -> Option<&ArgValue> {
        self.args
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
}

impl From<i64> for ArgValue {
    fn from(value: i64) -> Self {
        ArgValue::Number(value)
    }
}

impl From<bool> for ArgValue {
    fn from(value: bool) -> Self {
        ArgValue::Bool(value)
    }
}

impl From<&str> for ArgValue {
    fn from(value: &str) -> Self {
        ArgValue::Text(value.to_string())
    }
}

impl From<String> for ArgValue {
    fn from(value: String) -> Self {
        ArgValue::Text(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandErrorKind {
    UnknownCommand,
    UnknownArgument,
    DuplicateArgument,
    MissingArgument,
    WrongType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError {
    pub kind: CommandErrorKind,
    pub command: String,
    pub detail: String,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} ({})",
            self.command,
            self.detail,
            error_label(self.kind)
        )
    }
}

fn error_label(kind: CommandErrorKind) -> &'static str {
    match kind {
        CommandErrorKind::UnknownCommand => "unknown command",
        CommandErrorKind::UnknownArgument => "unknown argument",
        CommandErrorKind::DuplicateArgument => "duplicate argument",
        CommandErrorKind::MissingArgument => "missing argument",
        CommandErrorKind::WrongType => "wrong type",
    }
}

/// Check an invocation against the catalogue.
pub fn validate(invocation: &Invocation) -> Result<&'static CommandSpec, CommandError> {
    let Some(command) = spec(invocation.name()) else {
        return Err(CommandError {
            kind: CommandErrorKind::UnknownCommand,
            command: invocation.name().to_string(),
            detail: format!("no command is named {:?}", invocation.name()),
        });
    };
    for (index, (name, _)) in invocation.args().iter().enumerate() {
        if invocation.args()[..index]
            .iter()
            .any(|(earlier, _)| earlier == name)
        {
            return Err(CommandError {
                kind: CommandErrorKind::DuplicateArgument,
                command: command.name.to_string(),
                detail: format!("{name:?} is given twice"),
            });
        }
    }
    for (name, _) in invocation.args() {
        if !command.args.iter().any(|arg| arg.name == name) {
            return Err(CommandError {
                kind: CommandErrorKind::UnknownArgument,
                command: command.name.to_string(),
                detail: format!("{name:?} is not an argument of {}", command.name),
            });
        }
    }
    for arg in command.args {
        let value = invocation.get(arg.name);
        let Some(value) = value else {
            if arg.required {
                return Err(CommandError {
                    kind: CommandErrorKind::MissingArgument,
                    command: command.name.to_string(),
                    detail: format!("{:?} is required", arg.name),
                });
            }
            continue;
        };
        if !matches(arg.kind, value) {
            return Err(CommandError {
                kind: CommandErrorKind::WrongType,
                command: command.name.to_string(),
                detail: format!("{:?} is not {}", arg.name, kind_label(arg.kind)),
            });
        }
    }
    Ok(command)
}

fn matches(kind: ArgKind, value: &ArgValue) -> bool {
    match (kind, value) {
        (ArgKind::Number { min, max }, ArgValue::Number(number)) => (min..=max).contains(number),
        (ArgKind::Text, ArgValue::Text(text)) => !text.trim().is_empty(),
        (ArgKind::Bool, ArgValue::Bool(_)) => true,
        (ArgKind::Choice(options), ArgValue::Text(text)) => options.contains(&text.as_str()),
        _ => false,
    }
}

fn kind_label(kind: ArgKind) -> String {
    match kind {
        ArgKind::Number { min, max } => format!("a number in {min}–{max}"),
        ArgKind::Text => "a non-empty string".to_string(),
        ArgKind::Bool => "true or false".to_string(),
        ArgKind::Choice(options) => format!("one of {}", options.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_a_unique_name_and_a_summary() {
        for (index, command) in COMMANDS.iter().enumerate() {
            assert!(!command.summary.is_empty(), "{}", command.name);
            assert!(command.name.contains('.'), "{}", command.name);
            assert!(
                !COMMANDS[..index]
                    .iter()
                    .any(|earlier| earlier.name == command.name),
                "{} is listed twice",
                command.name
            );
            for arg in command.args {
                assert!(!arg.name.is_empty());
            }
        }
    }

    #[test]
    fn every_default_shortcut_names_a_command() {
        for (name, accelerator) in crate::config::DEFAULT_SHORTCUTS {
            assert!(spec(name).is_some(), "{name} has no command");
            assert!(!accelerator.is_empty(), "{name} has an empty shortcut");
        }
    }

    #[test]
    fn a_plain_invocation_validates() {
        let command = validate(&Invocation::new("app.quit")).expect("app.quit");
        assert_eq!(command.name, "app.quit");
    }

    #[test]
    fn an_unknown_command_is_refused() {
        let error = validate(&Invocation::new("app.explode")).expect_err("unknown");
        assert_eq!(error.kind, CommandErrorKind::UnknownCommand);
    }

    #[test]
    fn unknown_and_duplicate_arguments_are_refused() {
        let error = validate(&Invocation::new("window.new").arg("path", "/tmp/x"))
            .expect_err("unknown argument");
        assert_eq!(error.kind, CommandErrorKind::UnknownArgument);
        assert!(error.detail.contains("path"), "{error}");

        let error = validate(&Invocation::new("app.quit").arg("x", 1i64).arg("x", 2i64))
            .expect_err("duplicate");
        assert_eq!(error.kind, CommandErrorKind::DuplicateArgument);
    }

    #[test]
    fn argument_rules() {
        let number = ArgKind::Number { min: 0, max: 10 };
        assert!(!matches(number, &ArgValue::Number(11)));
        assert!(matches(number, &ArgValue::Number(10)));
        assert!(!matches(ArgKind::Text, &ArgValue::Text("  ".into())));
        assert!(matches(ArgKind::Text, &ArgValue::Text("x".into())));
        assert!(!matches(
            ArgKind::Choice(&["a", "b"]),
            &ArgValue::Text("c".into())
        ));
        assert!(!matches(ArgKind::Bool, &ArgValue::Number(1)));
    }

    #[test]
    fn the_error_display_names_the_command() {
        let error = validate(&Invocation::new("nope")).expect_err("unknown");
        assert!(error.to_string().starts_with("nope: "), "{error}");
        assert!(error.to_string().contains("unknown command"), "{error}");
    }
}
