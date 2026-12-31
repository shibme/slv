//! What Tab suggests.
//!
//! The scripts in the folder `completion` ask `slv __complete`, followed by the words up to the
//! cursor. The last one is still being typed, and may be empty. Every line of the answer is a
//! suggestion, maybe with a tab and a description. The last line is a colon and a number, which
//! tells the shell whether it may suggest files if nothing else fits.
//!
//! People keep such scripts in files, some of them for years. So the question and the answer stay
//! as they are, and `__completeNoDesc` is the same without descriptions.

use crate::output::{date, one_line};
use crate::{Cli, name_of};
use clap::{Arg, ArgAction, Command, CommandFactory, ValueEnum, ValueHint};
use slv_core::crypto::PublicKey;
use slv_core::environments::Environment;
use slv_core::helpers;
use slv_core::history::{Entry, Event, ItemChangeKind, VaultRepository};
use slv_core::profiles;
use slv_core::vaults::{Vault, VaultError};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Nobody waits longer for a suggestion.
const PATIENCE: Duration = Duration::from_millis(500);
/// Unless it comes from a web server.
const PATIENCE_WITH_SERVERS: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

pub fn script(shell: Shell, with_descriptions: bool) -> String {
    let script = match shell {
        Shell::Bash => include_str!("completion/slv.bash"),
        Shell::Zsh => include_str!("completion/slv.zsh"),
        Shell::Fish => include_str!("completion/slv.fish"),
        Shell::Powershell => include_str!("completion/slv.ps1"),
        Shell::Elvish => include_str!("completion/slv.elv"),
    };
    match with_descriptions {
        true => script.to_string(),
        false => script.replace(" __complete ", " __completeNoDesc "),
    }
}

/// Whether the shell may suggest files. The numbers are those in the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Files {
    Maybe = 0,
    Never = 4,
}

#[derive(Debug)]
struct Suggestion {
    text: String,
    description: String,
}

impl Suggestion {
    fn new(text: impl Into<String>, description: impl ToString) -> Self {
        Self {
            text: text.into(),
            description: description.to_string(),
        }
    }
}

/// The answer to a script, if that is what the arguments of SLV are for.
pub fn answer(args: impl Iterator<Item = OsString>) -> Option<String> {
    let mut args = args.map(|arg| arg.to_string_lossy().into_owned());
    let with_descriptions = match args.next()?.as_str() {
        "__complete" => true,
        "__completeNoDesc" => false,
        _ => return None,
    };
    let mut words: Vec<String> = args.collect();
    let typed = words.pop().unwrap_or_default();
    let mut root = Cli::command();
    root.build();
    let (suggestions, files) = suggest(&root, &words, &typed);
    let mut answer = String::new();
    for Suggestion { text, description } in suggestions {
        // Names can come from anybody. Whoever hides something in one doesn't get it suggested.
        if one_line(&text) != text {
            continue;
        }
        answer.push_str(&text);
        if with_descriptions && !description.is_empty() {
            answer.push('\t');
            answer.push_str(&one_line(&description));
        }
        answer.push('\n');
    }
    Some(format!("{answer}:{}\n", files as u8))
}

fn suggest(root: &Command, words: &[String], typed: &str) -> (Vec<Suggestion>, Files) {
    let nothing = (Vec::new(), Files::Never);
    let Some(line) = Line::read(root, words) else {
        return nothing;
    };
    // The answer to `--vault=a` is a file, without `--vault=`.
    let (mut found, typed, files) = if let Some(option) = line.waiting {
        line.values(option, typed)
    } else if line.has_only_words {
        return (Vec::new(), Files::Maybe);
    } else if !typed.starts_with('-') {
        let (found, files) = line.next_words();
        (found, typed, files)
    } else if let Some((name, value)) = typed.split_once('=') {
        match line.find_option(name) {
            Some(option) => line.values(option, value),
            None => return nothing,
        }
    } else {
        (line.next_options(true), typed, Files::Never)
    };
    // Upper and lower case only matter if there is something that fits exactly.
    let is_exact = found.iter().any(|s| s.text.starts_with(typed));
    let in_lower_case = typed.to_lowercase();
    found.retain(|s| match is_exact {
        true => s.text.starts_with(typed),
        false => s.text.to_lowercase().starts_with(&in_lower_case),
    });
    (found, files)
}

/// The words before the cursor, read in the same way as the commands do it.
struct Line<'a> {
    /// From `slv` itself down to the command at the end
    commands: Vec<&'a Command>,
    options: Vec<(&'a Arg, String)>,
    /// An option whose value comes next
    waiting: Option<&'a Arg>,
    /// How many words are neither a command nor an option
    others: usize,
    /// Behind `--`, or behind a program and its options, nothing belongs to SLV any more.
    has_only_words: bool,
}

impl<'a> Line<'a> {
    /// Nothing if there is a command that doesn't exist.
    fn read(root: &'a Command, words: &[String]) -> Option<Self> {
        let mut line = Self {
            commands: vec![root],
            options: Vec::new(),
            waiting: None,
            others: 0,
            has_only_words: false,
        };
        for word in words {
            if let Some(option) = line.waiting.take() {
                line.options.push((option, word.clone()));
            } else if line.has_only_words {
                line.others += 1;
            } else if word == "--" {
                line.has_only_words = true;
            } else if word.starts_with('-') && word.len() > 1 {
                line.read_option(word);
            } else if let Some(command) = line.command().find_subcommand(word) {
                line.commands.push(command);
            } else {
                let next = line.command().get_positionals().nth(line.others)?;
                line.has_only_words = next.is_trailing_var_arg_set();
                line.others += 1;
            }
        }
        Some(line)
    }

    /// Reads `--name`, `--name=value`, `-n`, `-n=value` or `-nvalue`.
    fn read_option(&mut self, word: &str) {
        let (name, value) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (word, None),
        };
        if let Some(option) = self.find_option(name) {
            // `-q` only has a value if there is a `=`.
            let needs_value = option.get_action().takes_values()
                && option.get_num_args().is_none_or(|n| n.min_values() > 0);
            match value {
                None if needs_value => self.waiting = Some(option),
                value => {
                    let value = value.unwrap_or_default().to_string();
                    self.options.push((option, value));
                }
            }
        } else if let Some((end, _)) = word.char_indices().nth(2)
            && let Some(option) = self.find_option(&word[..end])
        {
            self.options.push((option, word[end..].to_string()));
        }
    }

    fn command(&self) -> &'a Command {
        self.commands.last().expect("at least slv itself")
    }

    fn path(&self) -> Vec<&'a str> {
        let names = self.commands.iter().skip(1);
        names.map(|command| command.get_name()).collect()
    }

    fn find_option(&self, name: &str) -> Option<&'a Arg> {
        let mut options = self.command().get_arguments();
        options.find(|option| match name.strip_prefix("--") {
            Some(long) => option.get_long() == Some(long),
            None => {
                let short = option.get_short().map(|short| format!("-{short}"));
                short.as_deref() == Some(name)
            }
        })
    }

    /// The options that can come next. As long as some are missing that the command can't do
    /// without, only those. If nobody has typed a `-` yet, those with a single letter would only be
    /// in the way, and so would those that every command has.
    fn next_options(&self, has_dash: bool) -> Vec<Suggestion> {
        let mut options: Vec<&Arg> = self.command().get_arguments().collect();
        options.retain(|option| {
            let is_used = self
                .options
                .iter()
                .any(|(o, _)| o.get_id() == option.get_id());
            let is_repeatable = matches!(option.get_action(), ArgAction::Append);
            // Every command has these.
            let is_common = matches!(option.get_id().as_str(), "help" | "quiet");
            !option.is_positional()
                && !option.is_hide_set()
                && (!is_used || is_repeatable)
                && (has_dash || !is_common)
        });
        if options.iter().any(|option| self.is_missing(option)) {
            options.retain(|option| self.is_missing(option));
        }
        let mut found = Vec::new();
        for option in options {
            let description = option.get_help().cloned().unwrap_or_default();
            let long = option.get_long().map(|long| format!("--{long}"));
            let short = option.get_short().map(|short| format!("-{short}"));
            for name in long.into_iter().chain(short.filter(|_| has_dash)) {
                found.push(Suggestion::new(name, &description));
            }
        }
        found.sort_by(|a, b| a.text.cmp(&b.text));
        found
    }

    fn is_missing(&self, option: &Arg) -> bool {
        let id = option.get_id().as_str();
        // Some commands only check this when they run.
        let is_necessary = match (self.path().as_slice(), id) {
            (["vault", "list"], _) => false,
            (["vault", ..], "vault") => true,
            (["env", "new", "service", ..], "name") => true,
            (["env", "show"], "env_def") => true,
            _ => option.is_required_set() && !option.is_positional(),
        };
        is_necessary && self.options.iter().all(|(option, _)| option.get_id() != id)
    }

    /// What can come next if it isn't clear yet that it will be an option.
    fn next_words(&self) -> (Vec<Suggestion>, Files) {
        let command = self.command();
        let is_first = self.commands.len() == 1;
        let commands = command.get_subcommands().filter(|command| {
            // It is there for every command, but one of them is enough.
            !command.is_hide_set() && (is_first || command.get_name() != "help")
        });
        let commands = commands.map(|command| {
            let about = command.get_about().cloned().unwrap_or_default();
            Suggestion::new(command.get_name(), about)
        });
        let mut found: Vec<_> = commands.collect();
        found.sort_by(|a, b| a.text.cmp(&b.text));
        let has_commands = !found.is_empty();
        let word = command.get_positionals().nth(self.others);
        if let Some(word) = word {
            found.extend(possible_values(word));
        }
        let options = command.get_arguments();
        let is_incomplete = options.into_iter().any(|option| self.is_missing(option));
        if is_incomplete || (word.is_none() && !has_commands) {
            found.extend(self.next_options(false));
        }
        let files = match word {
            Some(word) if !is_incomplete => files_for(word),
            _ => Files::Never,
        };
        (found, files)
    }

    /// The values for an option, and the part of what was typed that they have to fit to.
    fn values<'t>(&self, option: &Arg, typed: &'t str) -> (Vec<Suggestion>, &'t str, Files) {
        let mut found = match (self.path().as_slice(), option.get_id().as_str()) {
            // This file must not exist yet.
            (["vault", "new"], "vault") => Vec::new(),
            (_, "vault") => vaults(),
            (["vault", "get" | "put" | "rm"], "name" | "names") => self.secrets(),
            (["vault", "history" | "restore"], "name" | "names") => self.secrets_of_all_times(),
            (["vault", "get" | "restore"], "commit") => self.commits(),
            (["vault", "get"], "format") => ["json", "yaml", "envar"]
                .map(|format| Suggestion::new(format, ""))
                .into(),
            (["profile", "activate" | "rm"], "name") => {
                let names = profiles::list().unwrap_or_default().into_iter();
                names.map(|name| Suggestion::new(name, "")).collect()
            }
            (["vault", "access", "rm"], "env_search") => self.readers(names),
            (["vault", "access", "rm"], "env_pubkey") => {
                let mut found = self.readers(keys);
                found.extend(self.strangers());
                found
            }
            (_, "env_search") => names(&environments()),
            (_, "env_pubkey") => keys(&environments()),
            _ => possible_values(option),
        };
        let delimiter = option.get_value_delimiter();
        let given = self
            .options
            .iter()
            .filter(|(o, _)| o.get_id() == option.get_id());
        let mut given: Vec<&str> = given.map(|(_, value)| value.as_str()).collect();
        // In `alice,bo`, only the last name is still open.
        let begin = delimiter.and_then(|delimiter| typed.rfind(delimiter));
        let begin = begin.map_or("", |end| &typed[..=end]);
        given.push(begin);
        let is_given = |text: &str| {
            let mut values = given.iter().flat_map(|value| match delimiter {
                Some(delimiter) => value.split(delimiter).collect(),
                None => vec![*value],
            });
            values.any(|value| value == text)
        };
        found.retain(|suggestion| !is_given(&suggestion.text));
        for suggestion in &mut found {
            suggestion.text.insert_str(0, begin);
        }
        (found, typed, files_for(option))
    }

    /// What somebody has already chosen for an option.
    fn given(&self, name: &str) -> Vec<String> {
        let given = self.options.iter();
        let given = given.filter(|(option, _)| option.get_long() == Some(name));
        given.map(|(_, value)| value.clone()).collect()
    }

    /// The secrets that the vault has, or had at the chosen commit.
    fn secrets(&self) -> Vec<Suggestion> {
        let commit = self.given("commit").pop();
        self.ask_vault(move |file| {
            let vault = match commit {
                Some(commit) => VaultRepository::of(file)?.vault_at(&commit)?,
                None => Vault::open(file)?,
            };
            let names = vault.get_item_names().into_iter();
            Ok(names.map(|name| Suggestion::new(name, "")).collect())
        })
    }

    /// The secrets along with those that are gone, each with its last change.
    fn secrets_of_all_times(&self) -> Vec<Suggestion> {
        if !self.given("commit").is_empty() {
            return self.secrets();
        }
        self.ask_vault(|file| {
            let history = VaultRepository::of(file)?.history(Some(PATIENCE), None)?;
            let mut found = BTreeMap::new();
            for (name, entry) in history.last_changes() {
                found.insert(name.to_string(), describe(entry));
            }
            for name in Vault::open(file)
                .map(|vault| vault.get_item_names())
                .unwrap_or_default()
            {
                found.entry(name).or_default();
            }
            for entry in &history.entries {
                for item in entry.items() {
                    let name = item.name.clone();
                    found
                        .entry(name)
                        .or_insert_with(|| format!("gone, {}", describe(entry)));
                }
            }
            let found = found.into_iter();
            Ok(found
                .map(|(name, text)| Suggestion::new(name, text))
                .collect())
        })
    }

    /// The commits with a new value for one of the chosen secrets, or else all that have changed the
    /// vault.
    fn commits(&self) -> Vec<Suggestion> {
        let names = self.given("name");
        self.ask_vault(move |file| {
            let history = VaultRepository::of(file)?.history(Some(PATIENCE), None)?;
            let is_wanted = |entry: &&Entry| {
                let mut items = entry.items();
                let mut events = entry.changes.iter().map(|change| &change.event);
                match names.is_empty() {
                    true => !events.any(|e| matches!(e, Event::Deleted | Event::Unreadable(_))),
                    false => items.any(|item| {
                        item.kind != ItemChangeKind::Removed && names.contains(&item.name)
                    }),
                }
            };
            let entries = history.entries.iter().filter(is_wanted);
            let commits = entries.filter_map(|entry| {
                let commit = entry.commit.as_ref()?;
                Some(Suggestion::new(&commit.short_id, describe(entry)))
            });
            Ok(commits.collect())
        })
    }

    /// Those who can read the vault and are in the profile. Nobody else can lose this access.
    fn readers(&self, suggest: fn(&[Environment]) -> Vec<Suggestion>) -> Vec<Suggestion> {
        self.ask_vault(move |file| {
            let readers = Vault::open(file)?.list_accessors()?;
            let readers: BTreeSet<_> = readers.iter().filter_map(PublicKey::owner).collect();
            let mut envs = environments();
            envs.retain(|env| owner_of(env).is_some_and(|owner| readers.contains(&owner)));
            Ok(suggest(&envs))
        })
    }

    /// The keys of those who can read the vault, but are not in the profile. No name finds them there,
    /// not even if they have been in it before.
    fn strangers(&self) -> Vec<Suggestion> {
        self.ask_vault(|file| {
            let mut others = environments();
            let profile = profiles::get_active_profile();
            let has_profile = profile.is_ok();
            // This one is for emergencies, so nobody should take it away by accident.
            let root = profile.and_then(|profile| profile.get_known_root());
            others.extend(root.ok().flatten());
            others.extend(Environment::get_self());
            let mut known: BTreeSet<_> = others.iter().filter_map(owner_of).collect();
            let mut readers = Vault::open(file)?.list_accessors()?;
            // An environment can have two keys, and loses access with either of them.
            readers.retain(|reader| reader.owner().is_none_or(|owner| known.insert(owner)));
            let mut found = Vec::new();
            for (reader, env) in readers.iter().zip(profiles::find_known_envs(&readers)) {
                let about = match &env {
                    Some(env) => format!("{}, no longer in the profile", name_of(env)),
                    None if has_profile => format!("{}, not in the profile", reader.short()),
                    None => reader.short(),
                };
                found.push((env.is_none(), about, reader.to_slv_string()?));
            }
            // First those who have a name
            found.sort();
            let found = found.into_iter();
            Ok(found
                .map(|(_, about, key)| Suggestion::new(key, about))
                .collect())
        })
    }

    /// Asks something about the vault in the line. Without an answer, this ends together with the
    /// program.
    fn ask_vault(
        &self,
        question: impl FnOnce(&str) -> Result<Vec<Suggestion>, VaultError> + Send + 'static,
    ) -> Vec<Suggestion> {
        let Some(file) = self.given("vault").pop() else {
            return Vec::new();
        };
        // The shell has not replaced this yet.
        let home = std::env::home_dir().unwrap_or_default();
        let file = match file.strip_prefix("~/") {
            Some(file) => home.join(file).to_string_lossy().into_owned(),
            None => file,
        };
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || sender.send(question(&file).unwrap_or_default()));
        let answer = receiver.recv_timeout(PATIENCE_WITH_SERVERS);
        answer.unwrap_or_default()
    }
}

/// When a change was made, by whom, and why.
fn describe(entry: &Entry) -> String {
    let Some(commit) = &entry.commit else {
        return "not committed yet".to_string();
    };
    let date = date(&commit.date);
    format!("{date}, {}: {}", commit.author, commit.title())
}

fn files_for(argument: &Arg) -> Files {
    match argument.get_value_hint() {
        ValueHint::Unknown => Files::Never,
        _ => Files::Maybe,
    }
}

fn possible_values(argument: &Arg) -> Vec<Suggestion> {
    let is_switch = !argument.get_action().takes_values();
    let values = argument.get_possible_values().into_iter();
    values
        .filter(|value| !is_switch && !value.is_hide_set())
        .map(|value| {
            Suggestion::new(
                value.get_name(),
                value.get_help().cloned().unwrap_or_default(),
            )
        })
        .collect()
}

fn vaults() -> Vec<Suggestion> {
    let Ok(dir) = std::env::current_dir() else {
        return Vec::new();
    };
    let files = helpers::nearby_vault_files(&dir, PATIENCE).into_iter();
    files.map(|file| Suggestion::new(file, "")).collect()
}

/// The environments of the active profile.
fn environments() -> Vec<Environment> {
    let profile = profiles::get_active_profile();
    let envs = profile.and_then(|profile| profile.list_known_envs());
    envs.unwrap_or_default()
}

fn owner_of(env: &Environment) -> Option<Vec<u8>> {
    env.get_public_key().ok()?.owner()
}

fn email_or_type(env: &Environment) -> &str {
    match env.email.is_empty() {
        true => &env.env_type,
        false => &env.email,
    }
}

fn names(envs: &[Environment]) -> Vec<Suggestion> {
    let envs = envs.iter().filter(|env| !env.name.is_empty());
    let mut found: Vec<_> = envs
        .map(|env| Suggestion::new(&env.name, email_or_type(env)))
        .collect();
    found.sort_by(|a, b| a.text.cmp(&b.text));
    found.dedup_by(|a, b| a.text == b.text);
    found
}

/// A key can be longer than the whole window. So there are only those of environments that a search for
/// their name doesn't find alone. For your own, there is `--env-self`.
fn keys(envs: &[Environment]) -> Vec<Suggestion> {
    let own = Environment::get_self().as_ref().and_then(owner_of);
    let texts: Vec<_> = envs.iter().map(Environment::search_text).collect();
    let is_alone = |name: &str| {
        let name = name.to_lowercase();
        // For the command, another word begins after a comma.
        let words: Vec<_> = name.split(',').filter(|word| !word.is_empty()).collect();
        let is_found = |text: &&String| words.iter().any(|word| text.contains(word));
        texts.iter().filter(is_found).count() == 1
    };
    let envs = envs.iter().filter(|env| {
        let is_own = own.is_some() && own == owner_of(env);
        !is_own && !is_alone(&env.name)
    });
    let mut found: Vec<_> = envs
        .map(|env| {
            let about = format!("{}, {}", name_of(env), email_or_type(env));
            Suggestion::new(&env.public_key, about)
        })
        .collect();
    found.sort_by(|a, b| a.description.cmp(&b.description));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What comes after `line`, without descriptions. The word at its end is still being typed.
    fn after(line: &str) -> (Vec<String>, Files) {
        let mut words: Vec<String> = line.split(' ').map(String::from).collect();
        let typed = words.pop().unwrap();
        let mut root = Cli::command();
        root.build();
        let (found, files) = suggest(&root, &words, &typed);
        (found.into_iter().map(|s| s.text).collect(), files)
    }

    #[test]
    fn commands_and_options_are_suggested() {
        for (line, expected) in [
            ("va", vec!["vault"]),
            ("v", vec!["vault", "version"]),
            ("vault g", vec!["get"]),
            ("secrets acc", vec!["access"]),
            ("env new ", vec!["self", "service"]),
            ("vault put -v x --f", vec!["--file", "--force"]),
            ("vault get -v x --base64 --b", vec![]),
            // Repeating it adds one more.
            (
                "vault access grant -v x -k a --env-pub",
                vec!["--env-pubkey"],
            ),
            ("completion z", vec!["zsh"]),
            ("vault get -v x --format=", vec!["json", "yaml", "envar"]),
            ("vault get -v x --format y", vec!["yaml"]),
        ] {
            assert_eq!(
                after(line),
                (expected_texts(&expected), Files::Never),
                "{line}"
            );
        }
    }

    fn expected_texts(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    #[test]
    fn what_a_command_needs_comes_first() {
        for (line, expected) in [
            ("vault get ", vec!["--vault"]),
            ("vault get -", vec!["--vault", "-v"]),
            ("env add ", vec!["--env-def"]),
            (
                "env new service azure --name x ",
                vec!["--key-name", "--vault-url"],
            ),
            ("profile new git -n x --", vec!["--repo"]),
        ] {
            assert_eq!(
                after(line),
                (expected_texts(&expected), Files::Never),
                "{line}"
            );
        }
        for line in ["vault list -v", "vault put -vx ", "vault put --vault=x "] {
            assert_ne!(after(line).0, ["--vault"], "{line}");
        }
    }

    #[test]
    fn files_are_only_suggested_where_one_can_be() {
        for line in [
            "vault new -v ",
            "vault ref -v x --file ",
            "vault ref -v x --file=a",
            "vault run -v x -- ",
            "vault run -v x -- cat --",
            "vault run -v x cat -",
        ] {
            assert_eq!(after(line), (vec![], Files::Maybe), "{line}");
        }
        for line in [
            "profile new git --name ",
            "vault put -v x --value ",
            "nothing ",
        ] {
            assert_eq!(after(line), (vec![], Files::Never), "{line}");
        }
    }

    #[test]
    fn hidden_names_stay_hidden() {
        for line in ["__", "vault put -v x --sec", "vault put -v x --secret="] {
            assert_eq!(after(line).0, Vec::<String>::new(), "{line}");
        }
        assert_eq!(after("we").0, ["web"]);
    }

    #[test]
    fn scripts_ask_with_or_without_descriptions() {
        for shell in Shell::value_variants() {
            let count = |with, text| script(*shell, with).matches(text).count();
            assert_eq!(count(true, " __complete "), 1, "{shell:?}");
            assert_eq!(count(true, "__completeNoDesc"), 0, "{shell:?}");
            assert_eq!(count(false, " __complete "), 0, "{shell:?}");
            assert_eq!(count(false, " __completeNoDesc "), 1, "{shell:?}");
        }
    }

    #[test]
    fn the_answer_is_what_scripts_expect() {
        let ask = |words: &[&str]| answer(words.iter().map(OsString::from));
        let text = ask(&["__complete", "version", "--v"]).unwrap();
        assert_eq!(text, ":4\n");
        let text = ask(&["__complete", "vers"]).unwrap();
        assert_eq!(text, "version\tShow version information\n:4\n");
        let text = ask(&["__completeNoDesc", "vers"]).unwrap();
        assert_eq!(text, "version\n:4\n");
        assert!(ask(&["__complete"]).unwrap().starts_with("completion\t"));
        assert_eq!(ask(&["version"]), None);
        assert_eq!(ask(&[]), None);
    }
}
