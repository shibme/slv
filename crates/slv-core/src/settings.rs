//! What a team has decided for everybody who uses its profile: `settings.yaml`, next to the list of
//! its environments. That prevents mistakes, but it can't stop anybody who wants to get around it.

use crate::commons;
use serde_json::Value;

pub(crate) const SETTINGS_FILE_NAMES: [&str; 2] = ["settings.yaml", "settings.yml"];

const ACCESS_ONLY_FOR_TEAM: &str = "accessOnlyForTeam";

/// What happens if somebody breaks a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Warn,
    Block,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// For access to a vault that somebody gives to an environment outside of the profile. Without
    /// it, everybody can get access.
    pub access_only_for_team: Option<Action>,
    /// Names that mean nothing here. It could be a mistake, or a newer version knows them.
    pub unknown: Vec<String>,
}

impl Settings {
    /// Nobody should believe in a rule that doesn't work, so a wrong value is an error.
    pub(crate) fn parse(content: &[u8]) -> Result<Self, String> {
        let mut settings = Self::default();
        let fields = match commons::parse_yaml_value(content)? {
            Value::Object(fields) => fields,
            Value::Null => return Ok(settings),
            _ => return Err("it has no names with values".to_string()),
        };
        for (name, value) in fields {
            match name.as_str() {
                ACCESS_ONLY_FOR_TEAM => {
                    settings.access_only_for_team = Action::parse(&name, &value)?;
                }
                _ => settings.unknown.push(name),
            }
        }
        Ok(settings)
    }
}

impl Action {
    /// A name without a value is the same as no name at all.
    fn parse(name: &str, value: &Value) -> Result<Option<Self>, String> {
        match value {
            Value::Null => Ok(None),
            Value::String(text) if text == "warn" => Ok(Some(Self::Warn)),
            Value::String(text) if text == "block" => Ok(Some(Self::Block)),
            _ => Err(format!("{name} has to be block or warn")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_applies_only_if_it_is_written_correctly() {
        let read = |text: &str| Settings::parse(text.as_bytes());
        let action = |text: &str| read(text).unwrap().access_only_for_team;
        assert_eq!(action("accessOnlyForTeam: block\n"), Some(Action::Block));
        assert_eq!(
            action("# Why: 2026-12\naccessOnlyForTeam: 'warn' # for now\n"),
            Some(Action::Warn)
        );
        for nothing in ["", "# nothing yet\n", "{}", "accessOnlyForTeam:\n"] {
            assert_eq!(read(nothing).unwrap(), Settings::default(), "{nothing}");
        }
        for wrong in ["true", "false", "Block", "blok", "[block]", "1"] {
            assert_eq!(
                read(&format!("accessOnlyForTeam: {wrong}")).unwrap_err(),
                "accessOnlyForTeam has to be block or warn",
                "{wrong}"
            );
        }
        assert!(read("accessOnlyForTeam").is_err());
        assert!(read("accessOnlyForTeam: [").is_err());
        // A mistake in the name must not go unnoticed.
        let settings = read("accessOnlyforTeam: block\nminimumVersion: 1.0.0\n").unwrap();
        assert_eq!(settings.access_only_for_team, None);
        assert_eq!(settings.unknown, ["accessOnlyforTeam", "minimumVersion"]);
    }
}
