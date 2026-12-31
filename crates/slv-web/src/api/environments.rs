//! Environments: who can read vaults. Passwords and bindings are only ever entered in the terminal.

use super::vaults::copy_text;
use super::{Failure, Outcome, profiles as own_profiles, system};
use crate::shared::{Access, Created, Shared};
use crate::terminal::{Handle, Question};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slv_core::crypto::PublicKey;
use slv_core::environments::{Environment, SERVICE, USER};
use slv_core::envproviders::{self, ProviderError, SecretBinding};
use slv_core::input::{Asker, PasswordPolicy};
use slv_core::profiles::{self, Change, Profile, ProfileError};
use slv_core::session::{self, SessionError};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub fn key_of(text: &str) -> Result<PublicKey, Failure> {
    let text = text.trim();
    let key = match text.starts_with("SLV_EDS_") {
        true => Environment::from_def_str(text)?.public_key,
        false => text.to_string(),
    };
    Ok(PublicKey::from_string(&key)?)
}

/// The keys of readers, which come as public keys or as definitions.
pub fn keys_of(texts: &[String]) -> Result<Vec<PublicKey>, Failure> {
    texts.iter().map(|text| key_of(text)).collect()
}

fn owner_of(env: &Environment) -> Option<Vec<u8>> {
    PublicKey::from_string(&env.public_key).ok()?.owner()
}

/// Names for keys: from the profile, as far as this computer knows it, and the user.
pub struct People {
    list: Vec<(Vec<u8>, Environment)>,
    me: Option<Vec<u8>>,
    root: Option<Vec<u8>>,
}

impl People {
    /// Doesn't ask any server, because somebody is waiting.
    pub fn known(shared: &Shared) -> Self {
        let profile = profiles::get_active_profile().ok();
        let root = profile
            .as_ref()
            .and_then(|p| p.get_known_root().ok().flatten());
        let own = Environment::get_self();
        let known = profile.and_then(|profile| profile.list_known_envs().ok());
        let everybody = own
            .iter()
            .chain(&root)
            .cloned()
            .chain(known.unwrap_or_default());
        let key_in_use = shared.access().key;
        let key_in_use = key_in_use.and_then(|mut key| key.public_key(false).ok()?.owner());
        Self {
            me: key_in_use.or_else(|| own.as_ref().and_then(owner_of)),
            root: root.as_ref().and_then(owner_of),
            list: everybody
                .filter_map(|env| Some((owner_of(&env)?, env)))
                .collect(),
        }
    }

    fn find(&self, owner: &[u8]) -> Option<&Environment> {
        Some(&self.list.iter().find(|(other, _)| other == owner)?.1)
    }

    pub fn name_of(&self, key: &PublicKey) -> String {
        let env = key.owner().and_then(|owner| self.find(&owner));
        let name = env.map(|env| env.name.clone());
        let name = name.filter(|name| !name.is_empty());
        name.unwrap_or_else(|| key.short())
    }

    /// A reader of a vault. The same environment can be there with two keys.
    pub fn describe(&self, key: &PublicKey) -> Outcome {
        let owner = key.owner().unwrap_or_default();
        let env = self.find(&owner);
        Ok(self.with_marks(
            &owner,
            json!({
                "key": key.to_slv_string()?,
                "isQuantumSafe": key.is_quantum_safe(),
                "isKnown": env.is_some(),
                "name": env.map(|env| &env.name),
                "email": env.map(|env| &env.email),
                "type": env.map(|env| &env.env_type),
                "tags": env.map(|env| &env.tags),
            }),
        ))
    }

    fn with_marks(&self, owner: &[u8], mut card: Value) -> Value {
        let is = |other: &Option<Vec<u8>>| other.as_deref() == Some(owner);
        card["isMe"] = is(&self.me).into();
        card["isRoot"] = is(&self.root).into();
        let digest = Sha256::digest(owner);
        let id = digest[..8].iter().map(|byte| format!("{byte:02x}"));
        card["owner"] = id.collect::<String>().into();
        card
    }

    pub fn card(&self, env: &Environment) -> Value {
        let key = PublicKey::from_string(&env.public_key).ok();
        let owner = key.as_ref().and_then(PublicKey::owner).unwrap_or_default();
        let binding = SecretBinding::from_string(&env.binding);
        self.with_marks(
            &owner,
            json!({
                "key": env.public_key,
                "isQuantumSafe": key.is_some_and(|key| key.is_quantum_safe()),
                "isKnown": true,
                "name": env.name,
                "email": env.email,
                "type": env.env_type,
                "tags": env.tags,
                "binding": binding.map_or(String::new(), |binding| binding.provider),
            }),
        )
    }

    /// The environment whose key SLV uses at the moment.
    pub fn in_use(&self, shared: &Shared) -> Option<Environment> {
        let mut key = shared.access().key?;
        let public_key = key.public_key(true).ok()?;
        let known = self.find(&public_key.owner()?).cloned();
        known.or_else(|| {
            Some(Environment {
                public_key: public_key.to_slv_string().ok()?,
                ..Environment::default()
            })
        })
    }
}

#[derive(Deserialize)]
pub struct Freshness {
    /// Update the profile first, if it is time for that.
    #[serde(default, rename = "isDue")]
    is_due: bool,
}

pub fn list(shared: &Shared, Freshness { is_due }: Freshness) -> Outcome {
    let _profiles = shared.profiles();
    let mut environments = Vec::new();
    let mut profile = Value::Null;
    if let Ok(active) = profiles::get_active_profile() {
        environments = match is_due {
            true => active.list_envs()?,
            false => active.list_known_envs().unwrap_or_default(),
        };
        profile = own_profiles::describe(&active, true);
    }
    let people = People::known(shared);
    environments.sort_by_key(|env| env.name.to_lowercase());
    let own = Environment::get_self();
    let root = people.root.as_ref().and_then(|root| people.find(root));
    Ok(json!({
        "profile": profile,
        "self": own.map(|env| people.card(&env)),
        "inUse": people.in_use(shared).map(|env| people.card(&env)),
        "root": root.map(|env| people.card(env)),
        "list": environments.iter().map(|env| people.card(env)).collect::<Vec<_>>(),
    }))
}

#[derive(Deserialize)]
pub struct ByKey {
    key: String,
}

/// An environment that the page has got from SLV before.
fn find(shared: &Shared, key: &str) -> Result<Environment, Failure> {
    if let Some(created) = shared.created(key) {
        return Ok(created.environment);
    }
    let people = People::known(shared);
    let mut list = people.list.into_iter().map(|(_, env)| env);
    list.find(|env| env.public_key == key)
        .ok_or_else(|| "SLV doesn't know this environment any more.".into())
}

pub fn details(shared: &Shared, ByKey { key }: ByKey) -> Outcome {
    let env = find(shared, &key)?;
    let mut card = People::known(shared).card(&env);
    // With a binding to a key service, the definition is only for those who need it.
    let is_secret = envproviders::has_shareable_binding(&env);
    card["hasSecretDefinition"] = is_secret.into();
    if !is_secret {
        card["definition"] = envproviders::shareable_definition(&env)?.into();
    }
    Ok(card)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Definition,
    Binding,
    /// The secret key of a new environment, which SLV shows only once.
    Key,
}

#[derive(Deserialize)]
pub struct Reveal {
    key: String,
    part: Part,
    #[serde(default)]
    copy: bool,
}

pub fn reveal(shared: &Shared, wanted: Reveal) -> Outcome {
    let env = find(shared, &wanted.key)?;
    let (text, name) = match wanted.part {
        Part::Definition => (envproviders::shareable_definition(&env)?, "definition"),
        Part::Binding => (env.binding.clone(), "secret binding"),
        Part::Key => {
            let created = shared.created(&wanted.key);
            let key = created.and_then(|created| created.secret_key);
            (
                key.ok_or("The secret key is gone. SLV doesn't keep it.")?,
                "secret key",
            )
        }
    };
    let verb = if wanted.copy { "copied" } else { "shown" };
    shared.log(verb, name, &env.name);
    Ok(match wanted.copy {
        true => copy_text(&text),
        false => json!({ "value": text }),
    })
}

#[derive(Deserialize)]
pub struct Definition {
    definition: String,
}

fn parse(definition: &str) -> Result<Environment, Failure> {
    let env = Environment::from_def_str(definition.trim())
        .map_err(|error| format!("This is no definition of an environment: {error}"))?;
    key_of(&env.public_key)?;
    Ok(env)
}

pub fn read_definition(shared: &Shared, Definition { definition }: Definition) -> Outcome {
    let env = parse(&definition)?;
    let people = People::known(shared);
    let is_there = owner_of(&env).is_some_and(|owner| people.find(&owner).is_some());
    Ok(json!({ "environment": people.card(&env), "isThere": is_there }))
}

/// The active profile, if SLV can change it.
fn writable_profile() -> Result<Profile, Failure> {
    let profile = profiles::get_active_profile()?;
    match profile.is_push_supported() {
        true => Ok(profile),
        false => {
            let name = profile.name();
            Err(format!("SLV can't change the profile {name}, it can only read it.").into())
        }
    }
}

/// Changes the active profile. If its server doesn't take that, the page asks the user, and may come back
/// for a branch of its own.
fn change(shared: &Shared, what: &'static str, change: &Change, propose: bool) -> Outcome {
    let _profiles = shared.profiles();
    let mut profile = writable_profile()?;
    let result = match propose {
        true => profile.propose(change),
        false => profile.change(change).map(|()| None),
    };
    let proposal = result.map_err(|error| match error {
        ProfileError::Refused(reason) => Failure::new("refused", profile.describe_refusal(&reason)),
        error => error.into(),
    })?;
    let names: Vec<_> = change.envs().iter().map(|env| env.name.as_str()).collect();
    let (what, place) = match &proposal {
        Some(proposal) => ("proposed", proposal.branch.as_str()),
        None => (what, profile.name()),
    };
    shared.log(what, names.join(", "), place);
    Ok(json!({ "proposal": proposal }))
}

#[derive(Deserialize)]
pub struct Newcomer {
    /// What somebody has sent
    #[serde(default)]
    definition: String,
    /// Instead of that, the key of an environment that SLV knows, such as a new one
    #[serde(default)]
    key: String,
    #[serde(default, rename = "asRoot")]
    as_root: bool,
    #[serde(default)]
    propose: bool,
}

pub fn add(shared: &Shared, new: Newcomer) -> Outcome {
    let env = match new.key.is_empty() {
        true => parse(&new.definition)?,
        false => find(shared, &new.key)?,
    };
    match new.as_root {
        true => change(shared, "new root", &Change::Root(env), new.propose),
        false => change(shared, "added", &Change::Put(env), new.propose),
    }
}

#[derive(Deserialize)]
pub struct Edit {
    key: String,
    name: String,
    email: String,
    tags: Vec<String>,
    #[serde(default)]
    propose: bool,
}

pub fn edit(shared: &Shared, new: Edit) -> Outcome {
    let mut env = find(shared, &new.key)?;
    if new.name.trim().is_empty() {
        return Err("An environment needs a name.".into());
    }
    env.name = new.name.trim().to_string();
    env.set_email(new.email.trim());
    env.tags.clear();
    env.add_tags(&new.tags);
    change(shared, "changed", &Change::Put(env), new.propose)
}

#[derive(Deserialize)]
pub struct Member {
    key: String,
    #[serde(default)]
    propose: bool,
}

pub fn set_root(shared: &Shared, Member { key, propose }: Member) -> Outcome {
    let env = find(shared, &key)?;
    change(shared, "new root", &Change::Root(env), propose)
}

pub fn remove(shared: &Shared, Member { key, propose }: Member) -> Outcome {
    let env = find(shared, &key)?;
    change(shared, "removed", &Change::Remove(vec![env]), propose)
}

#[derive(Deserialize)]
pub struct New {
    /// `password`, `direct`, or a key service
    provider: String,
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default, rename = "isClassic")]
    is_classic: bool,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
    /// Also add it to the active profile.
    #[serde(default)]
    add: bool,
}

pub fn create(shared: &Shared, new: New) -> Outcome {
    let name = new.name.trim();
    if name.is_empty() {
        return Err("An environment needs a name.".into());
    }
    let mut inputs = new.inputs;
    inputs.retain(|_, value| !value.trim().is_empty());
    inputs
        .values_mut()
        .for_each(|value| *value = value.trim().to_string());
    // The library also takes the name of a file here, but the page must not choose files.
    let is_no_key = |value: &String| !value.starts_with("-----BEGIN");
    if inputs
        .get(envproviders::RSA_PUB_KEY_REF_NAME)
        .is_some_and(is_no_key)
    {
        return Err(
            "Paste the public key itself. It begins with -----BEGIN PUBLIC KEY-----.".into(),
        );
    }
    // Nobody should get a new key along with an error that could have been known before.
    if new.add {
        writable_profile()?;
    }
    let is_own = new.provider == envproviders::PASSWORD_PROVIDER_ID;
    let mut password = Vec::new();
    if is_own {
        confirm_replacement(shared)?;
        password = ask_new_password(shared, name).ok_or_else(Failure::declined)?;
        let text = String::from_utf8_lossy(&password).into_owned();
        inputs.insert(envproviders::PASSWORD_PROVIDER_ID.to_string(), text);
    }
    let (mut env, secret_key) = match new.provider.as_str() {
        "direct" => {
            let (env, key) = Environment::new(name, SERVICE, !new.is_classic)?;
            (env, Some(key.to_slv_string()))
        }
        provider => {
            let kind = if is_own { USER } else { SERVICE };
            let env = envproviders::new_env(provider, name, kind, &inputs, !new.is_classic)?;
            (env, None)
        }
    };
    env.set_email(new.email.trim());
    env.add_tags(&new.tags);
    if is_own {
        env.set_as_self()?;
        let key = envproviders::open_with_password(&env.binding, &password)?;
        session::forget();
        shared.set_access(Access {
            key: Some(key),
            problem: None,
        });
        offer_to_save(shared, &env.binding, &password);
    }
    shared.log("created", name, "environment");
    // It exists in any case, so the page has to show it.
    let mut problem = None;
    if new.add {
        problem = change(shared, "added", &Change::Put(env.clone()), false).err();
    }
    let card = People::known(shared).card(&env);
    let has_key = secret_key.is_some();
    shared.keep(Created {
        environment: env,
        secret_key,
    });
    Ok(json!({ "environment": card, "hasSecretKey": has_key, "problem": problem }))
}

/// The binding of the old environment would be gone, and everything with it that only that one can
/// open.
fn confirm_replacement(shared: &Shared) -> Result<(), Failure> {
    let Some(old) = Environment::get_self() else {
        return Ok(());
    };
    let question = Question::Confirm {
        text: format!("Replace your environment {} on this computer?", old.name),
        details: vec![
            "SLV forgets its secret binding. Without a copy of that, nobody can use the environment any more."
                .to_string(),
        ],
        needs_y: true,
    };
    shared.ask(question).map(drop).ok_or_else(Failure::declined)
}

fn ask_new_password(shared: &Shared, name: &str) -> Option<Vec<u8>> {
    let policy = PasswordPolicy::default();
    let mut problem = String::new();
    loop {
        let first = shared.ask(Question::Secret {
            text: format!("New password for {name}"),
            details: format!("It needs {}.", policy.rules()),
            problem,
        })?;
        if let Err(reason) = policy.validate(&String::from_utf8_lossy(&first)) {
            problem = format!("Try again: {reason}.");
            continue;
        }
        let second = shared.ask(Question::Secret {
            text: "The same password again".to_string(),
            details: String::new(),
            problem: String::new(),
        })?;
        if first == second {
            return Some(first);
        }
        problem = "Try again: the two were not the same.".to_string();
    }
}

fn offer_to_save(shared: &Shared, binding: &str, password: &[u8]) {
    let question = Question::Confirm {
        text: SAVE_QUESTION.to_string(),
        details: vec![SAVE_DETAILS.to_string()],
        needs_y: false,
    };
    if shared.ask(question).is_some()
        && let Err(error) = envproviders::save_password(binding, password)
    {
        slv_core::notices::add(error.to_string());
    }
}

const SAVE_QUESTION: &str = "Remember this password?";
const SAVE_DETAILS: &str =
    "It goes into the keychain of this system, and SLV doesn't ask for it the next time.";

/// Uses a definition with a binding as the environment of this computer.
pub fn register(shared: &Shared, Definition { definition }: Definition) -> Outcome {
    let mut env = parse(&definition)?;
    if env.env_type != USER {
        return Err("Only the environment of a person can be your own.".into());
    }
    confirm_replacement(shared)?;
    if env.binding.is_empty() {
        let question = Question::Secret {
            text: format!("Secret binding of {}", env.name),
            details: "It begins with SLV_ESB_. You got it when the environment was created."
                .to_string(),
            problem: String::new(),
        };
        let binding = shared.ask(question).ok_or_else(Failure::declined)?;
        env.binding = String::from_utf8_lossy(&binding).trim().to_string();
    }
    SecretBinding::from_string(&env.binding)?;
    env.set_as_self()?;
    shared.log("own environment", &env.name, "");
    shared.forget();
    open(shared)
}

/// Tries again to get the key of the environment.
pub fn open(shared: &Shared) -> Outcome {
    open_environment(shared);
    Ok(system::me(shared))
}

/// Gets the key of the environment, from wherever it comes. If there is a password that SLV doesn't
/// know, the user enters it in the terminal, or decides to go on without the key.
pub fn open_environment(shared: &Shared) {
    let name = Environment::get_self()
        .map(|env| env.name)
        .unwrap_or_default();
    let mut problem = String::new();
    let access = loop {
        shared.asker.begin(&name, &problem);
        let wrong = ProviderError::InvalidPassword.to_string();
        match session::get_secret_key() {
            Ok(key) => {
                break Access {
                    key: Some(key),
                    problem: None,
                };
            }
            Err(SessionError::NotConfigured) => break Access::default(),
            Err(_) if shared.asker.was_declined() => {
                let problem = "You have started without your key.";
                break Access {
                    key: None,
                    problem: Some(problem.to_string()),
                };
            }
            // It wasn't one from the keychain, so the user can try again.
            Err(error) if error.to_string() == wrong && shared.asker.was_asked() => {
                problem = "That wasn't the password. Try again.".to_string();
            }
            Err(error) => {
                break Access {
                    key: None,
                    problem: Some(error.to_string()),
                };
            }
        }
    };
    shared.set_access(access);
}

/// Shows the questions of the library in the terminal of `slv web`.
pub struct InTerminal {
    terminal: Handle,
    name: Mutex<String>,
    problem: Mutex<String>,
    was_asked: AtomicBool,
    was_declined: AtomicBool,
}

impl InTerminal {
    pub fn new(terminal: Handle) -> Arc<Self> {
        Arc::new(Self {
            terminal,
            name: Mutex::default(),
            problem: Mutex::default(),
            was_asked: AtomicBool::new(false),
            was_declined: AtomicBool::new(false),
        })
    }

    fn begin(&self, name: &str, problem: &str) {
        *self.name.lock().expect("name lock") = name.to_string();
        *self.problem.lock().expect("problem lock") = problem.to_string();
        self.was_asked.store(false, Ordering::SeqCst);
        self.was_declined.store(false, Ordering::SeqCst);
    }

    fn was_asked(&self) -> bool {
        self.was_asked.load(Ordering::SeqCst)
    }

    fn was_declined(&self) -> bool {
        self.was_declined.load(Ordering::SeqCst)
    }
}

impl Asker for InTerminal {
    fn hidden(&self, _: &str) -> Option<Vec<u8>> {
        let name = self.name.lock().expect("name lock").clone();
        let text = match name.is_empty() {
            true => "Password of your environment".to_string(),
            false => format!("Password of your environment {name}"),
        };
        let question = Question::Secret {
            text,
            details: "With Esc, SLV goes on without your key. You can add secrets then, but not read any."
                .to_string(),
            problem: self.problem.lock().expect("problem lock").clone(),
        };
        self.was_asked.store(true, Ordering::SeqCst);
        let answer = self.terminal.ask(question);
        self.was_declined.store(answer.is_none(), Ordering::SeqCst);
        answer
    }

    /// The library only has one: whether it may save the password.
    fn confirm(&self, _: &str) -> bool {
        let question = Question::Confirm {
            text: SAVE_QUESTION.to_string(),
            details: vec![SAVE_DETAILS.to_string()],
            needs_y: false,
        };
        self.terminal.ask(question).is_some()
    }
}

#[derive(Deserialize)]
pub struct Cluster {
    #[serde(default, rename = "isClassic")]
    is_classic: bool,
}

/// The Kubernetes cluster that `kubectl` uses at the moment, and the environment in it.
pub fn cluster(shared: &Shared, Cluster { is_classic }: Cluster) -> Outcome {
    let (name, address, user) = session::get_k8s_cluster_info()?;
    let key = session::get_cluster_public_key(!is_classic)?;
    let people = People::known(shared);
    Ok(json!({
        "name": name,
        "address": address,
        "user": user,
        "namespace": session::get_cluster_namespace(),
        "environment": people.describe(&PublicKey::from_string(&key)?)?,
    }))
}
