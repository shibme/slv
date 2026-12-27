//! Keeps the documentation in `website/content` and the commands in step.

use crate::Cli;
use clap::error::ErrorKind;
use clap::{Command, CommandFactory, Parser};
use std::collections::BTreeSet;
use std::fs;

fn read(name: &str) -> String {
    let path = format!(
        "{}/../../website/content/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// Splits shell text into commands and words. Knows quotes, comments, pipes and
/// continued lines, which is all that the documentation uses.
fn shell_commands(code: &str) -> Vec<Vec<String>> {
    let code = code.replace("\\\n", " ");
    let mut commands = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = code.chars().peekable();
    while let Some(ch) = chars.next() {
        // `<name>` stands for a value, `<` and `>` alone for files.
        let placeholder = match ch {
            '<' => chars.peek().is_some_and(|next| next.is_alphabetic()),
            '>' => word.as_ref().is_some_and(|word| word.contains('<')),
            _ => false,
        };
        match ch {
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                word.extend(chars.by_ref().take_while(|inner| *inner != ch));
            }
            '#' if word.is_none() => while chars.next_if(|next| *next != '\n').is_some() {},
            ' ' | '\t' => commands.last_mut().unwrap().extend(word.take()),
            '\n' | '|' | ';' | '&' | '(' | ')' | '<' | '>' if !placeholder => {
                commands.last_mut().unwrap().extend(word.take());
                commands.push(Vec::new());
            }
            _ => word.get_or_insert_default().push(ch),
        }
    }
    commands.last_mut().unwrap().extend(word);
    commands.retain(|words| {
        words
            .first()
            .is_some_and(|program| program == "slv" || program.ends_with("/slv"))
    });
    commands
}

/// Everything between ``` marks as (language, code), and the text around it.
fn split_code(document: &str) -> (Vec<(String, String)>, String) {
    let mut blocks = Vec::new();
    let mut text = String::new();
    let mut open: Option<(String, String)> = None;
    for line in document.lines() {
        match (&mut open, line.strip_prefix("```")) {
            (None, Some(language)) => open = Some((language.to_string(), String::new())),
            (Some(_), Some(_)) => blocks.extend(open.take()),
            (Some((_, code)), None) => {
                code.push_str(line);
                code.push('\n');
            }
            (None, None) => {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    assert!(open.is_none(), "a block of code has no end");
    (blocks, text)
}

#[test]
fn documented_commands_are_valid() {
    let mut problems = Vec::new();
    let mut checked = 0;
    for name in ["docs.md", "llms.md"] {
        let (blocks, text) = split_code(&read(name));
        for (language, code) in blocks {
            // Steps of a pipeline have commands behind `run:` or in a list.
            let code = if language == "yaml" {
                code.lines()
                    .map(|line| line.trim_start_matches(['-', ' ']))
                    .map(|line| line.strip_prefix("run: ").unwrap_or(line))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                code
            };
            for words in shell_commands(&code) {
                checked += 1;
                if let Err(error) = Cli::try_parse_from(&words) {
                    problems.push(format!("{name}: `{}`: {error}", words.join(" ")));
                }
            }
        }
        for code in text
            .lines()
            .flat_map(|line| line.split('`').skip(1).step_by(2))
        {
            for words in shell_commands(code) {
                checked += 1;
                // In a sentence, a command may stand without its options.
                let accepted = [
                    ErrorKind::MissingRequiredArgument,
                    ErrorKind::MissingSubcommand,
                    ErrorKind::DisplayHelp,
                    ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand,
                ];
                if let Err(error) = Cli::try_parse_from(&words)
                    && !accepted.contains(&error.kind())
                    && !code.contains("<command>")
                    && !code.contains("<shell>")
                {
                    problems.push(format!("{name}: `{code}`: {error}"));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(checked > 100, "only {checked} commands found");
}

/// The text below a heading, up to the next heading of any level.
fn section<'a>(document: &'a str, heading: &str) -> Option<&'a str> {
    let body = ["## ", "### ", "#### "]
        .iter()
        .find_map(|marks| document.split_once(&format!("\n{marks}{heading}\n")))?
        .1;
    Some(body.split_once("\n#").map_or(body, |(text, _)| text))
}

/// Where a command is described: below its own heading, or below that of the
/// command it belongs to. Small ones only have a line in a table or a list.
fn description<'a>(commands: &'a str, path: &str) -> Option<&'a str> {
    let headings = std::iter::successors(Some(path), |path| Some(path.rsplit_once(' ')?.0));
    headings
        .filter_map(|heading| Some((heading, section(commands, heading)?)))
        .find(|(heading, text)| *heading == path || text.contains(path))
        .map(|(_, text)| text)
        .or_else(|| commands.contains(&format!("`{path}")).then_some(commands))
}

fn long_options(command: &Command) -> BTreeSet<String> {
    command
        .get_arguments()
        .filter(|argument| !argument.is_hide_set())
        .filter_map(|argument| argument.get_long().map(|long| format!("--{long}")))
        .collect()
}

fn with_subcommands(command: &Command) -> Vec<&Command> {
    let below = command.get_subcommands().flat_map(with_subcommands);
    std::iter::once(command).chain(below).collect()
}

fn check_command(command: &Command, path: &str, commands: &str, problems: &mut Vec<String>) {
    let Some(text) = description(commands, path) else {
        problems.push(format!("{path} is not documented"));
        return;
    };
    // Options that mean the same everywhere are in a table at the start.
    let shared = commands.split_once("\n### ").map_or("", |(text, _)| text);
    let mentions = |name: &str| [text, shared].iter().any(|text| text.contains(name));

    let parent = path.rsplit_once(' ').map_or("", |(parent, _)| parent);
    for alias in command.get_all_aliases() {
        if !mentions(&format!("`{alias}`")) && !mentions(&format!("`{parent} {alias}`")) {
            problems.push(format!("{path}: the other name {alias} is not documented"));
        }
    }
    for option in long_options(command) {
        if !mentions(&format!("`{option}`")) && !mentions(&format!("`{path} {option}`")) {
            problems.push(format!("{path}: {option} is not documented"));
        }
    }
    let known: BTreeSet<String> = with_subcommands(command)
        .into_iter()
        .flat_map(long_options)
        .collect();
    let rows = section(commands, path).unwrap_or_default().lines();
    for names in rows.filter_map(|row| row.strip_prefix("| `")?.split('|').next()) {
        for name in names.split('`').filter(|name| name.starts_with("--")) {
            if name.starts_with("-- ") || known.contains(name) {
                continue;
            }
            problems.push(format!("{path} has no option {name}"));
        }
    }
    for child in command
        .get_subcommands()
        .filter(|child| !child.is_hide_set())
    {
        if child.get_name() != "help" {
            check_command(
                child,
                &format!("{path} {}", child.get_name()),
                commands,
                problems,
            );
        }
    }
}

#[test]
fn every_command_and_option_is_documented() {
    let document = read("docs.md");
    let (_, commands) = document
        .split_once("\n## Commands\n")
        .expect("a part about commands");
    let commands = commands
        .split_once("\n## ")
        .map_or(commands, |(text, _)| text);
    let mut command = Cli::command();
    command.build();
    let mut problems = Vec::new();
    check_command(&command, "slv", commands, &mut problems);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
