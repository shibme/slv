//! Why a command has not done what it should: a text for people, and a code for scripts.
//!
//! The library only says what is wrong, because others use it too. What to do about it, with the
//! commands of SLV, is added here.

use slv_core::crypto::CryptoError;
use slv_core::environments::EnvironmentError;
use slv_core::envproviders::ProviderError;
use slv_core::profiles::ProfileError;
use slv_core::session::SessionError;
use slv_core::vaults::VaultError;

/// Something went wrong, or somebody has answered with no.
pub const FAILED: i32 = 1;
/// The command itself isn't right, so SLV hasn't even tried it.
pub const WRONG_USE: i32 = 2;
/// Something that the command names doesn't exist.
pub const NOT_FOUND: i32 = 3;
/// There is no key, or it doesn't open this.
pub const NO_ACCESS: i32 = 4;

#[derive(Debug)]
pub struct Failure {
    pub code: i32,
    pub text: String,
    /// What to do now, in lines of its own.
    pub advice: String,
    /// False if somebody has only said no.
    pub is_error: bool,
}

impl Failure {
    pub fn new(code: i32, text: impl Into<String>) -> Self {
        Self {
            code,
            text: text.into(),
            advice: String::new(),
            is_error: true,
        }
    }

    pub fn wrong_use(text: impl Into<String>) -> Self {
        Self::new(WRONG_USE, text)
    }

    pub fn not_found(text: impl Into<String>) -> Self {
        Self::new(NOT_FOUND, text)
    }

    /// Somebody has answered with no. A script has to notice that, but it is no error.
    pub fn declined(text: impl Into<String>) -> Self {
        Self {
            is_error: false,
            ..Self::new(FAILED, text)
        }
    }

    pub fn with_advice(self, advice: impl Into<String>) -> Self {
        Self {
            advice: advice.into(),
            ..self
        }
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self::new(FAILED, text)
    }
}

impl From<CryptoError> for Failure {
    fn from(error: CryptoError) -> Self {
        error.to_string().into()
    }
}

impl From<VaultError> for Failure {
    fn from(error: VaultError) -> Self {
        let (code, advice) = match &error {
            VaultError::NotAccessible => (
                NO_ACCESS,
                "Ask one of its readers to run `slv vault access grant` for you.",
            ),
            VaultError::Locked => (NO_ACCESS, ""),
            VaultError::NotFound
            | VaultError::ItemNotFound
            | VaultError::CommitNotFound(_)
            | VaultError::NotFoundAt(_) => (NOT_FOUND, ""),
            VaultError::LastReader => {
                // Others show this in one line.
                let failure = Self::from("nobody could open the vault any more".to_string());
                return failure.with_advice("Give somebody else access first.");
            }
            VaultError::WrappedKeysNotFound => (FAILED, "Get an older version of it from Git."),
            VaultError::NoHistory => (FAILED, "Commit the vault first."),
            _ => (FAILED, ""),
        };
        Self::new(code, error.to_string()).with_advice(advice)
    }
}

impl From<SessionError> for Failure {
    fn from(error: SessionError) -> Self {
        let advice = match &error {
            SessionError::NotConfigured => {
                "Create one with `slv env new self`, or set SLV_ENV_SECRET_KEY."
            }
            SessionError::NoSecretKeyInVariable => {
                "The key starts with SLV_ESK_. What starts with SLV_ESB_ belongs into SLV_ENV_SECRET_BINDING."
            }
            SessionError::NoBindingInVariable => {
                "It starts with SLV_ESB_. Maybe the end is missing."
            }
            SessionError::Provider(error) => return error.clone().into(),
            SessionError::Message(text) => return text.clone().into(),
        };
        Self::new(NO_ACCESS, error.to_string()).with_advice(advice)
    }
}

impl From<ProviderError> for Failure {
    fn from(error: ProviderError) -> Self {
        let (code, advice) = match &error {
            ProviderError::PasswordNotSet => (
                NO_ACCESS,
                "Run this in a terminal, or set SLV_ENV_SECRET_PASSWORD.",
            ),
            ProviderError::InvalidPassword => (NO_ACCESS, ""),
            _ => (FAILED, ""),
        };
        Self::new(code, error.to_string()).with_advice(advice)
    }
}

impl From<ProfileError> for Failure {
    fn from(error: ProfileError) -> Self {
        let (code, advice) = match &error {
            ProfileError::NoActiveProfileSet => (
                NOT_FOUND,
                "Create one with `slv profile new`, or choose one with `slv profile activate`.",
            ),
            ProfileError::ProfileNotFound | ProfileError::PathDoesNotExist => {
                (NOT_FOUND, "`slv profile list` shows those that you have.")
            }
            ProfileError::DeletingActiveProfile => (
                FAILED,
                "Choose another one first, with `slv profile activate`.",
            ),
            ProfileError::ExposedCredentials => (
                FAILED,
                "Or add --allow-http if that is no problem in your network.",
            ),
            ProfileError::NotInTeam(_) => (
                FAILED,
                "If you are sure whose key it is, add it to the profile first, with `slv env add`.",
            ),
            ProfileError::Refused(_) => (
                FAILED,
                "Nothing has changed. If your team reviews changes first, --propose puts this one on a branch of its own.",
            ),
            ProfileError::RefusedBranch(..) => (
                FAILED,
                "Nothing has changed. Add the change to environments.yaml yourself, on a branch that the server takes.",
            ),
            _ => (FAILED, ""),
        };
        Self::new(code, error.to_string()).with_advice(advice)
    }
}

impl From<EnvironmentError> for Failure {
    fn from(error: EnvironmentError) -> Self {
        let code = match &error {
            EnvironmentError::EnvNotFound => NOT_FOUND,
            _ => FAILED,
        };
        Self::new(code, error.to_string())
    }
}
