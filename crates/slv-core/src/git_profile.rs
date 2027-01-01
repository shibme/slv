//! Profiles in a Git repository, with libgit2. The Rust library `gix` can't push yet.

use crate::commons;
use crate::profiles::{ProfileError, Proposal};
use git2::{
    Commit, Cred, CredentialType, Direction, FetchOptions, IndexAddOption, PushOptions, Remote,
    RemoteCallbacks, Repository, ResetType, Signature,
};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::iter;
use std::path::Path;
use std::sync::Once;

const CONNECT_TIMEOUT_MS: i32 = 10_000;
/// How long a server may say nothing at all.
const SERVER_TIMEOUT_MS: i32 = 60_000;
/// More than any server has to say about a refusal.
const MAX_EXPLANATION: usize = 500;
/// The folder for branches with a change that somebody has to look at first.
const OWN_BRANCHES: &str = "slv";

const GIT_URL_REGEX_PATTERN: &str = r"(?i)^(?:(https?|git|ssh)://[A-Za-z0-9_.@\-~:/]+\.git|[A-Za-z0-9_.\-]+@[A-Za-z0-9_.\-]+:[A-Za-z0-9_./~\-]+\.git)$";

const CONFIG_REPO_KEY: &str = "repo";
const CONFIG_BRANCH_KEY: &str = "branch";
const CONFIG_COMMITTER_EMAIL_KEY: &str = "committer-email";
const CONFIG_COMMITTER_NAME_KEY: &str = "committer-name";
const CONFIG_HTTP_USER_KEY: &str = "username";
const CONFIG_HTTP_TOKEN_KEY: &str = "token";
const CONFIG_SSH_KEY: &str = "ssh-key";

#[derive(Clone, Debug)]
enum GitAuth {
    None,
    Basic { username: String, token: String },
    SshKey { key: String },
    SshAgent,
}

impl GitAuth {
    /// What a server gets if it asks. `name` is the one in the address.
    fn answer(&self, name: &str, allowed: CredentialType) -> Result<Cred, git2::Error> {
        let fail = |problem: String| Err(git2::Error::from_str(&problem));
        match self {
            Self::None => fail(self.refusal().to_string()),
            Self::Basic { username, token } => {
                match allowed.contains(CredentialType::USER_PASS_PLAINTEXT) {
                    true => Cred::userpass_plaintext(username, token),
                    false => fail("remote requested unsupported credential type".to_string()),
                }
            }
            Self::SshKey { key } => Cred::ssh_key_from_memory(name, None, key, None)
                .or_else(|error| fail(format!("failed to parse SSH key: {error}"))),
            Self::SshAgent => Cred::ssh_key_from_agent(name)
                .or_else(|error| fail(format!("SSH agent authentication failed: {error}"))),
        }
    }

    /// What it means if a server doesn't take the answer.
    fn refusal(&self) -> &'static str {
        match self {
            Self::None => {
                "the server asks for a user name and a token. Either the repository is private, or there is none"
            }
            Self::Basic { .. } => "the server has refused the user name or the token",
            Self::SshKey { .. } => "the server has refused the SSH key",
            Self::SshAgent => {
                "the SSH agent has no key that the server accepts, or it isn't running"
            }
        }
    }
}

/// Without this, a server that never answers would stop SLV forever.
#[allow(unsafe_code)]
fn prepare_network() {
    static DONE: Once = Once::new();
    // SAFETY: These are global settings, which nobody may read at the same time. Every use of the
    // network by libgit2 is in this module, and waits for this first.
    DONE.call_once(|| unsafe {
        let _ = git2::opts::set_server_connect_timeout_in_milliseconds(CONNECT_TIMEOUT_MS);
        let _ = git2::opts::set_server_timeout_in_milliseconds(SERVER_TIMEOUT_MS);
        // The library for SSH opens the list of known servers with a function that is from a time
        // before Unicode. So it wouldn't find the one of somebody with the name Jörg.
        #[cfg(windows)]
        libc::setlocale(libc::LC_CTYPE, c".UTF8".as_ptr());
    });
}

fn validate_git_url(url: &str, allow_file_url: bool) -> Result<(), String> {
    if allow_file_url && (url.starts_with("file://") || url.starts_with('/')) {
        return Ok(());
    }
    let re = Regex::new(GIT_URL_REGEX_PATTERN).expect("valid git URL regex");
    if !re.is_match(url) {
        return Err(format!("invalid git URL: {url}"));
    }
    Ok(())
}

fn auth_for(
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
) -> Result<GitAuth, String> {
    let url = config
        .get(CONFIG_REPO_KEY)
        .map(String::as_str)
        .unwrap_or("");
    validate_git_url(url, allow_file_url)?;
    if url.starts_with("file://") || url.starts_with('/') {
        return Ok(GitAuth::None);
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        let username = config
            .get(CONFIG_HTTP_USER_KEY)
            .cloned()
            .unwrap_or_default();
        let token = config
            .get(CONFIG_HTTP_TOKEN_KEY)
            .cloned()
            .unwrap_or_default();
        if !username.is_empty() && !token.is_empty() {
            Ok(GitAuth::Basic { username, token })
        } else if !username.is_empty() || !token.is_empty() {
            Err("both username and token must be provided for HTTP authentication".to_string())
        } else {
            Ok(GitAuth::None)
        }
    } else if let Some(ssh_key) = config.get(CONFIG_SSH_KEY).filter(|v| !v.is_empty()) {
        let key_bytes = if commons::file_exists(ssh_key) {
            std::fs::read(ssh_key)
                .map_err(|e| format!("failed to read SSH key file {ssh_key}: {e}"))?
        } else {
            ssh_key.as_bytes().to_vec()
        };
        let key = String::from_utf8(key_bytes)
            .map_err(|_| "failed to parse SSH key: key is not valid UTF-8 PEM".to_string())?;
        validate_ssh_private_key(&key)?;
        Ok(GitAuth::SshKey { key })
    } else {
        check_ssh_agent(ssh_auth_sock, cfg!(windows))?;
        Ok(GitAuth::SshAgent)
    }
}

fn check_ssh_agent(ssh_auth_sock: Option<&str>, is_windows: bool) -> Result<(), String> {
    match ssh_auth_sock.filter(|sock| !sock.is_empty()) {
        Some(sock) => {
            // Windows OpenSSH exposes the agent as a named pipe. Named pipes
            // do not behave like regular files for Path::exists, so accept
            // them directly and let libssh2 connect.
            if is_windows && (sock.starts_with(r"\\.\pipe\") || sock.starts_with("//./pipe/")) {
                return Ok(());
            }
            if !Path::new(sock).exists() {
                return Err(format!(
                    "SSH agent not available: SSH_AUTH_SOCK points to a missing socket ({sock})"
                ));
            }
            Ok(())
        }
        // libssh2's Windows agent backend also tries Pageant and the default
        // OpenSSH named pipe when SSH_AUTH_SOCK is unset.
        None if is_windows => Ok(()),
        None => Err(
            "SSH agent not available: SSH_AUTH_SOCK is not set; start ssh-agent or configure an ssh-key"
                .to_string(),
        ),
    }
}

fn validate_ssh_private_key(key: &str) -> Result<(), String> {
    let blocks = pem::parse_many(key)
        .map_err(|e| format!("failed to parse SSH key: expected PEM encoded private key: {e}"))?;
    let block = blocks
        .iter()
        .find(|block| {
            matches!(
                block.tag(),
                "OPENSSH PRIVATE KEY" | "RSA PRIVATE KEY" | "EC PRIVATE KEY" | "PRIVATE KEY"
            )
        })
        .ok_or_else(|| {
            "failed to parse SSH key: expected an OpenSSH/PEM private key".to_string()
        })?;
    if block.tag() == "OPENSSH PRIVATE KEY" {
        const MAGIC: &[u8] = b"openssh-key-v1\0";
        let contents = block.contents();
        if !contents.starts_with(MAGIC) {
            return Err("failed to parse SSH key: invalid OpenSSH key header".to_string());
        }
        let rest = &contents[MAGIC.len()..];
        if rest.len() < 4 {
            return Err("failed to parse SSH key: truncated OpenSSH key".to_string());
        }
        let len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        if len == 0 || rest.len() < 4 + len {
            return Err("failed to parse SSH key: invalid OpenSSH cipher name".to_string());
        }
        let cipher = &rest[4..4 + len];
        if cipher != b"none" {
            return Err(
                "failed to parse SSH key: encrypted SSH keys are not supported".to_string(),
            );
        }
        return Ok(());
    }
    if block.contents().first() != Some(&0x30) {
        return Err("failed to parse SSH key: invalid PEM private key DER".to_string());
    }
    if block.tag() == "RSA PRIVATE KEY" {
        use rsa::pkcs1::DecodeRsaPrivateKey;
        rsa::PrivateKey::from_pkcs1_der(block.contents())
            .map_err(|e| format!("failed to parse SSH key: {e}"))?;
    }
    Ok(())
}

/// Whoever wants to use the network needs these, so this is also the place for what has to come first.
fn callbacks(auth: &GitAuth) -> RemoteCallbacks<'static> {
    prepare_network();
    let auth = auth.clone();
    let mut last_url = None;
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(move |url, name, allowed| {
        // Most servers know everybody by this name, and by their keys.
        let name = name.unwrap_or("git");
        // SSH wants to know it first if the address has none.
        if allowed.contains(CredentialType::USERNAME) {
            return Cred::username(name);
        }
        // A server only asks again if it has refused the answer, and many lock somebody out after a few of those.
        match last_url.replace(url.to_string()).as_deref() == Some(url) {
            true => Err(git2::Error::from_str(auth.refusal())),
            false => auth.answer(name, allowed),
        }
    });
    callbacks
}

fn map_git_error(err: git2::Error) -> String {
    let message = err.message().to_string();
    let lower = message.to_lowercase();
    if lower.contains("authentication") || lower.contains("credentials") || lower.contains("401") {
        format!("git authentication failed: {message}")
    } else if lower.contains("non-fast-forward") || lower.contains("fetch first") {
        format!("non-fast-forward push rejected; pull before pushing: {message}")
    } else if lower.contains("ssh") && lower.contains("connect") {
        format!("SSH connection failed: {message}")
    } else if lower.contains("unknown remote ssh hostkey") {
        "SSH doesn't know this server yet, or it has another key now. Connect to it once with `ssh`, which says more"
            .to_string()
    } else {
        message
    }
}

fn setup_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
) -> Result<(), String> {
    let url = config.get(CONFIG_REPO_KEY).cloned().unwrap_or_default();
    let auth = auth_for(config, allow_file_url, ssh_auth_sock)?;
    let mut fetch_options = FetchOptions::new();
    fetch_options.remote_callbacks(callbacks(&auth));
    let mut builder = git2::build::RepoBuilder::new();
    builder.fetch_options(fetch_options);
    let branch = config.get(CONFIG_BRANCH_KEY).cloned().unwrap_or_default();
    if !branch.is_empty() {
        builder.branch(&branch).map_err(map_git_error)?;
    }
    builder.clone(&url, Path::new(dir)).map_err(map_git_error)?;
    Ok(())
}

fn open_repo(dir: &str) -> Result<Repository, String> {
    Repository::open(dir).map_err(|e| format!("failed to open git repository: {e}"))
}

fn current_branch(repo: &Repository) -> Result<String, String> {
    let head = repo.head().map_err(map_git_error)?;
    if !head.is_branch() {
        return Err("detached HEAD is not supported for profile sync".to_string());
    }
    head.shorthand().map(str::to_string).map_err(map_git_error)
}

/// The branch as it was on the server the last time.
fn on_server(branch: &str) -> String {
    format!("refs/remotes/origin/{branch}")
}

/// Makes the copy what it is in this commit. The files come first. If they can't be written, the next
/// pull has to know that.
fn follow(repo: &Repository, commit: &Commit<'_>) -> Result<(), String> {
    repo.reset(commit.as_object(), ResetType::Hard, None)
        .map_err(map_git_error)
}

/// Takes back a change that hasn't got to the server, without asking it.
pub(crate) fn undo(dir: &str) -> Result<(), String> {
    let repo = open_repo(dir)?;
    let known = repo.find_reference(&on_server(&current_branch(&repo)?));
    let known = known.and_then(|reference| reference.peel_to_commit());
    follow(&repo, &known.map_err(map_git_error)?)
}

/// Makes the copy the same as what is on the server. Returns how many changes were only here: the
/// server has refused them, or somebody has stopped SLV before it could send them.
fn pull_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
) -> Result<usize, String> {
    let auth = auth_for(config, allow_file_url, ssh_auth_sock)?;
    let repo = open_repo(dir)?;
    let branch = current_branch(&repo)?;
    let on_server = on_server(&branch);
    let refspec = format!("+refs/heads/{branch}:{on_server}");
    // As it was the last time.
    let known = repo.refname_to_id(&on_server);
    let mut remote = repo
        .find_remote("origin")
        .map_err(|e| format!("failed to find git remote origin: {e}"))?;
    let mut fetch_options = FetchOptions::new();
    fetch_options.remote_callbacks(callbacks(&auth));
    remote
        .fetch(&[refspec.as_str()], Some(&mut fetch_options), None)
        .map_err(map_git_error)?;
    let remote_commit = repo
        .find_reference(&on_server)
        .and_then(|reference| reference.peel_to_commit())
        .map_err(map_git_error)?;
    let head_commit = repo
        .head()
        .and_then(|h| h.peel_to_commit())
        .map_err(map_git_error)?;
    if head_commit.id() == remote_commit.id() {
        return Ok(0);
    }
    let only_here = match head_commit.tree_id() == remote_commit.tree_id() {
        true => 0,
        false => known
            .and_then(|known| repo.graph_ahead_behind(head_commit.id(), known))
            .map_or(0, |(ahead, _)| ahead),
    };
    follow(&repo, &remote_commit)?;
    Ok(only_here)
}

/// Returns false if there is nothing to commit.
fn commit_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    message: &str,
) -> Result<bool, String> {
    let repo = open_repo(dir)?;
    let mut index = repo.index().map_err(map_git_error)?;
    index
        .update_all(["*"].iter(), None)
        .map_err(map_git_error)?;
    index
        .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
        .map_err(map_git_error)?;
    index.write().map_err(map_git_error)?;
    let tree_id = index.write_tree().map_err(map_git_error)?;
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    if parent
        .as_ref()
        .is_some_and(|last| last.tree_id() == tree_id)
    {
        return Ok(false);
    }
    let tree = repo.find_tree(tree_id).map_err(map_git_error)?;

    let mut name = config
        .get(CONFIG_COMMITTER_NAME_KEY)
        .cloned()
        .unwrap_or_default();
    let mut email = config
        .get(CONFIG_COMMITTER_EMAIL_KEY)
        .cloned()
        .unwrap_or_default();
    if name.is_empty() || email.is_empty() {
        let cfg = repo.config().map_err(map_git_error)?;
        if name.is_empty() {
            name = cfg
                .get_string("user.name")
                .map_err(|_| "git committer name is not configured".to_string())?;
        }
        if email.is_empty() {
            email = cfg
                .get_string("user.email")
                .map_err(|_| "git committer email is not configured".to_string())?;
        }
    }
    let signature = Signature::now(&name, &email).map_err(map_git_error)?;
    let parents: Vec<&Commit<'_>> = parent.iter().collect();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )
    .map_err(map_git_error)?;
    Ok(true)
}

/// Why a server has refused a change. GitHub, GitLab and others explain it in what they say
/// meanwhile, between lines about their progress.
fn explain_refusal(status: &str, said: &str) -> String {
    let lines = said.split(['\n', '\r']).map(str::trim);
    let lines = lines.map(|line| line.trim_start_matches("error:").trim_start());
    let lines: Vec<_> = lines
        .filter(|line| !line.is_empty() && !line.contains("% ("))
        .collect();
    let said: String = lines.join(" ").chars().take(MAX_EXPLANATION).collect();
    match said.is_empty() {
        true => status.to_string(),
        false => format!("{status} ({said})"),
    }
}

/// Sends something to the server. Returns why it has refused that, if it has, and what else it says.
fn send(
    remote: &mut Remote<'_>,
    auth: &GitAuth,
    refspec: &str,
) -> Result<(Option<String>, String), String> {
    let (mut refusal, mut said) = (None, Vec::new());
    let mut callbacks = callbacks(auth);
    // To take the data but not the change is no error for libgit2, so it only tells that here.
    callbacks.push_update_reference(|_, status| {
        refusal = status.map(str::to_string);
        Ok(())
    });
    callbacks.sideband_progress(|text| {
        said.extend(text.iter().take(MAX_EXPLANATION * 10));
        true
    });
    let mut push_options = PushOptions::new();
    push_options.remote_callbacks(callbacks);
    let result = remote.push(&[refspec], Some(&mut push_options));
    drop(push_options);
    result.map_err(map_git_error)?;
    let said = String::from_utf8_lossy(&said).into_owned();
    let refusal = refusal.map(|status| explain_refusal(&status, &said));
    Ok((refusal, said))
}

/// Returns why the server has refused the change, if it has.
fn push_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
) -> Result<Option<String>, String> {
    let auth = auth_for(config, allow_file_url, ssh_auth_sock)?;
    let repo = open_repo(dir)?;
    let branch = current_branch(&repo)?;
    let mut remote = repo
        .find_remote("origin")
        .map_err(|e| format!("failed to find git remote origin: {e}"))?;
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    Ok(send(&mut remote, &auth, &refspec)?.0)
}

/// A name for a branch of a change, which no other one has.
fn free_branch(change: &str, is_taken: impl Fn(&str) -> bool) -> String {
    // Git can't have a branch and a folder with the same name.
    let separator = if is_taken(OWN_BRANCHES) { '-' } else { '/' };
    let name = format!("{OWN_BRANCHES}{separator}{change}");
    let others = (2..).map(|number| format!("{name}-{number}"));
    let mut names = iter::once(name.clone()).chain(others);
    names.find(|name| !is_taken(name)).unwrap_or(name)
}

/// Where the server offers to open a pull request for the branch, whatever it calls that. It may name
/// other addresses as well.
fn find_link(said: &str, branch: &str) -> Option<String> {
    let is_link = |word: &&str| word.starts_with("https://") || word.starts_with("http://");
    let is_for_branch =
        |link: &&str| (percent_decode_str(link).decode_utf8_lossy()).contains(branch);
    let mut links = said.split_whitespace().filter(is_link);
    links.find(is_for_branch).map(str::to_string)
}

/// Puts the newest commit on a branch of its own.
fn propose_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
    change: &str,
) -> Result<Result<Proposal, ProfileError>, String> {
    let auth = auth_for(config, allow_file_url, ssh_auth_sock)?;
    let repo = open_repo(dir)?;
    let into = current_branch(&repo)?;
    let head = repo.head().and_then(|head| head.peel_to_commit());
    let commit = head.map_err(map_git_error)?.id();
    // Without a name, libgit2 doesn't keep a copy of the new branch, which nobody needs here.
    let mut remote = repo
        .find_remote("origin")
        .and_then(|origin| repo.remote_anonymous(origin.url()?))
        .map_err(|e| format!("failed to find git remote origin: {e}"))?;
    let mut connection = remote
        .connect_auth(Direction::Push, Some(callbacks(&auth)), None)
        .map_err(map_git_error)?;
    let on_server = connection.list().map_err(map_git_error)?.iter();
    let on_server: BTreeSet<_> = on_server.map(|head| head.name().to_string()).collect();
    let branch = free_branch(change, |name| {
        on_server.contains(&format!("refs/heads/{name}"))
    });
    let refspec = format!("{commit}:refs/heads/{branch}");
    let (refusal, said) = send(connection.remote(), &auth, &refspec)?;
    Ok(match refusal {
        Some(reason) => Err(ProfileError::RefusedBranch(branch, reason)),
        None => Ok(Proposal {
            link: find_link(&said, &branch),
            branch,
            into,
        }),
    })
}

pub(crate) fn setup(dir: &str, config: &BTreeMap<String, String>) -> Result<(), String> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    setup_impl(dir, config, false, sock.as_deref())
}

pub(crate) fn pull(dir: &str, config: &BTreeMap<String, String>) -> Result<usize, String> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    pull_impl(dir, config, false, sock.as_deref())
}

/// Makes a change for everybody, unless there is none.
pub(crate) fn push(
    dir: &str,
    config: &BTreeMap<String, String>,
    message: &str,
) -> Result<(), ProfileError> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    if !commit_impl(dir, config, message).map_err(ProfileError::Message)? {
        return Ok(());
    }
    let refusal = push_impl(dir, config, false, sock.as_deref()).map_err(ProfileError::Message)?;
    refusal.map_or(Ok(()), |reason| Err(ProfileError::Refused(reason)))
}

/// Puts a change on a branch of its own, with `change` in its name. Nothing comes back if there is none.
pub(crate) fn propose(
    dir: &str,
    config: &BTreeMap<String, String>,
    message: &str,
    change: &str,
) -> Result<Option<Proposal>, ProfileError> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    if !commit_impl(dir, config, message).map_err(ProfileError::Message)? {
        return Ok(None);
    }
    let proposal = propose_impl(dir, config, false, sock.as_deref(), change);
    proposal.map_err(ProfileError::Message)?.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use git2::build::CheckoutBuilder;
    use std::fs;

    #[test]
    fn a_server_that_never_answers_does_not_stop_slv() {
        callbacks(&GitAuth::None);
        // SAFETY: Nobody changes them any more.
        #[allow(unsafe_code)]
        let timeouts = unsafe {
            (
                git2::opts::get_server_connect_timeout_in_milliseconds().unwrap(),
                git2::opts::get_server_timeout_in_milliseconds().unwrap(),
            )
        };
        assert_eq!(timeouts, (CONNECT_TIMEOUT_MS, SERVER_TIMEOUT_MS));
    }

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git_config(url: &str) -> BTreeMap<String, String> {
        let mut config = BTreeMap::new();
        config.insert(CONFIG_REPO_KEY.to_string(), url.to_string());
        config.insert("committer-name".to_string(), "Test User".to_string());
        config.insert(
            "committer-email".to_string(),
            "test@example.com".to_string(),
        );
        config
    }

    /// The usual settings of Git for Windows change the end of every line.
    fn read(file: impl AsRef<Path>) -> String {
        fs::read_to_string(file).unwrap().replace("\r\n", "\n")
    }

    /// A repository with a first commit on its branch `main`. Returns its address.
    fn new_remote(work: &Path) -> String {
        let bare_path = work.join("remote.git");
        Repository::init_bare(&bare_path).unwrap();
        let folder = std::path::absolute(&bare_path).unwrap();
        let folder = folder.to_str().unwrap().replace('\\', "/");
        let bare_url = format!("file:///{}", folder.trim_start_matches('/'));
        let seed_path = work.join("seed");
        let mut init_opts = git2::RepositoryInitOptions::new();
        init_opts.initial_head("main").unwrap();
        let seed_repo = Repository::init_opts(&seed_path, &init_opts).unwrap();
        fs::write(seed_path.join("seed.txt"), "seed").unwrap();
        let mut index = seed_repo.index().unwrap();
        index.add_path(Path::new("seed.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = seed_repo.find_tree(tree_id).unwrap();
        let sig = Signature::now("Test User", "test@example.com").unwrap();
        let commit_id = seed_repo
            .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
        seed_repo
            .remote("origin", &bare_url)
            .unwrap()
            .push(&["refs/heads/main:refs/heads/main"], None)
            .unwrap();
        assert!(!commit_id.is_zero());
        let bare_repo = Repository::open(&bare_path).unwrap();
        bare_repo.set_head("refs/heads/main").unwrap();
        bare_url
    }

    #[test]
    fn a_server_can_refuse_a_change() {
        let work = test_dir("git-refusal");
        let url = new_remote(&work);
        let config = git_config(&url);
        let [mine, other] = ["mine", "other"].map(|name| {
            let dir = work.join(name).to_str().unwrap().to_string();
            setup_impl(&dir, &config, true, None).unwrap();
            dir
        });
        // No commit may be the same as one before. Windows can't replace the file that is made of it.
        let change = |dir: &str, content: &str| {
            fs::write(Path::new(dir).join("environments.yaml"), content).unwrap();
            commit_impl(dir, &config, &format!("{content} in {dir}")).unwrap();
            push_impl(dir, &config, true, None).unwrap()
        };
        let pull = |dir: &str| pull_impl(dir, &config, true, None).unwrap();
        let read = |dir: &str| fs::read_to_string(Path::new(dir).join("environments.yaml")).ok();
        // If there is nobody to name in the history, nothing is left of the change.
        let nobody = BTreeMap::from([(CONFIG_COMMITTER_NAME_KEY.to_string(), "\0".to_string())]);
        fs::write(Path::new(&mine).join("environments.yaml"), "zero").unwrap();
        commit_impl(&mine, &nobody, "Change").unwrap_err();
        undo(&mine).unwrap();
        assert_eq!(read(&mine), None);
        assert_eq!(change(&mine, "one"), None);
        assert_eq!((pull(&mine), pull(&other), pull(&other)), (0, 0, 0));

        // Nobody can change a branch that is locked.
        let lock = work.join("remote.git/refs/heads/main.lock");
        fs::write(&lock, "").unwrap();
        for content in ["two", "three"] {
            let reason = change(&mine, content).unwrap();
            assert!(reason.contains("lock"), "{reason}");
        }
        assert_eq!(read(&mine).unwrap(), "three");
        // The next time, the copy is what everybody else has.
        assert_eq!((pull(&mine), pull(&mine)), (2, 0));
        assert_eq!(read(&mine).unwrap(), "one");
        // Nobody has to ask the server for that.
        change(&mine, "two again").unwrap();
        undo(&mine).unwrap();
        assert_eq!(read(&mine).unwrap(), "one");
        assert_eq!(pull(&mine), 0);

        // It is no problem either if others have changed something in the meantime.
        change(&mine, "four").unwrap();
        fs::remove_file(&lock).unwrap();
        assert_eq!(change(&other, "five"), None);
        assert_eq!((pull(&mine), pull(&mine)), (1, 0));
        assert_eq!(read(&mine).unwrap(), "five");

        // Or if they have made the same change.
        fs::write(&lock, "").unwrap();
        change(&mine, "six").unwrap();
        fs::remove_file(&lock).unwrap();
        assert_eq!(change(&other, "six"), None);
        assert_eq!((pull(&mine), pull(&mine)), (0, 0));

        // If the past of the repository is another one now, no change of this computer is lost.
        let bare = Repository::open(work.join("remote.git")).unwrap();
        let mut main = bare.find_reference("refs/heads/main").unwrap();
        let before = main.peel_to_commit().unwrap().parent_id(0).unwrap();
        main.set_target(before, "somebody has taken back a change")
            .unwrap();
        assert_eq!((pull(&mine), pull(&other)), (0, 0));
        assert_eq!((read(&mine), read(&other)).0.unwrap(), "five");
        assert_eq!(change(&mine, "seven"), None);
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn a_refusal_comes_with_the_words_of_the_server() {
        let github = "Resolving deltas:   0% (0/1)\rResolving deltas: 100% (1/1), done.\n\
            error: GH006: Protected branch update failed for refs/heads/main.\n\
            error: Changes must be made through a pull request.\n";
        assert_eq!(
            explain_refusal("protected branch hook declined", github),
            "protected branch hook declined (GH006: Protected branch update failed for \
             refs/heads/main. Changes must be made through a pull request.)"
        );
        let gitlab = "\nGitLab: You are not allowed to push code to protected branches.\n\n";
        assert_eq!(
            explain_refusal("pre-receive hook declined", gitlab),
            "pre-receive hook declined (GitLab: You are not allowed to push code to protected branches.)"
        );
        assert_eq!(explain_refusal("stale info", "\n"), "stale info");
        assert!(explain_refusal("no", &"é".repeat(5000)).len() < 1100);
    }

    #[test]
    fn a_change_can_wait_on_a_branch_of_its_own() {
        let work = test_dir("git-proposal");
        let config = git_config(&new_remote(&work));
        let dir = work.join("mine").to_str().unwrap().to_string();
        setup_impl(&dir, &config, true, None).unwrap();
        let list = Path::new(&dir).join("environments.yaml");
        let propose = |content: &str| {
            fs::write(&list, content).unwrap();
            assert!(commit_impl(&dir, &config, "Add dana").unwrap());
            let proposal = propose_impl(&dir, &config, true, None, "add-dana").unwrap();
            undo(&dir).unwrap();
            proposal
        };
        let proposal = |branch: &str| Proposal {
            branch: branch.to_string(),
            into: "main".to_string(),
            link: None,
        };
        assert_eq!(propose("one"), Ok(proposal("slv/add-dana")));
        assert_eq!(propose("two"), Ok(proposal("slv/add-dana-2")));
        let server = Repository::open(work.join("remote.git")).unwrap();
        let content_of = |branch: &str| {
            let file = server.revparse_single(&format!("{branch}:environments.yaml"));
            Some(file.ok()?.peel_to_blob().unwrap().content().to_vec())
        };
        assert_eq!(content_of("slv/add-dana").unwrap(), b"one");
        assert_eq!(content_of("slv/add-dana-2").unwrap(), b"two");
        // Nobody has it before somebody has looked at it, and that includes this computer.
        assert_eq!(content_of("main"), None);
        assert_eq!(pull_impl(&dir, &config, true, None), Ok(0));
        assert!(!list.exists());
        let here = open_repo(&dir).unwrap();
        assert!(here.revparse_single("origin/slv/add-dana").is_err());

        // The server can refuse that as well.
        let lock = work.join("remote.git/refs/heads/slv/add-dana-3.lock");
        fs::write(&lock, "").unwrap();
        match propose("three") {
            Err(ProfileError::RefusedBranch(branch, reason)) => {
                assert_eq!(branch, "slv/add-dana-3");
                assert!(reason.contains("lock"), "{reason}");
            }
            result => panic!("{result:?}"),
        }
        // Without a difference, there is nothing to look at.
        assert!(!commit_impl(&dir, &config, "Add nobody").unwrap());
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn a_branch_for_a_change_gets_a_name_that_is_free() {
        for (taken, name) in [
            (&[][..], "slv/add-dana"),
            (&["main", "slv/add-dan", "add-dana"], "slv/add-dana"),
            (&["slv/add-dana", "slv/add-dana-3"], "slv/add-dana-2"),
            // The list itself may be on such a branch.
            (&["slv"], "slv-add-dana"),
            (&["slv", "slv-add-dana"], "slv-add-dana-2"),
        ] {
            assert_eq!(free_branch("add-dana", |name| taken.contains(&name)), name);
        }
    }

    #[test]
    fn a_server_says_where_to_open_a_pull_request() {
        let github = "\nCreate a pull request for 'slv/add-dana' on GitHub by visiting:\n     \
            https://github.com/our-team/profile/pull/new/slv/add-dana\n\n";
        let gitlab = "\nTo create a merge request for slv/add-dana, visit:\n  https://gitlab.com/our-team/\
            profile/-/merge_requests/new?merge_request%5Bsource_branch%5D=slv%2Fadd-dana\n\n";
        let bitbucket = "\nCreate pull request for slv/add-dana:\n  \
            https://bitbucket.org/our-team/profile/pull-requests/new?source=slv/add-dana&t=1\n";
        let gitea = "\nCreate a new pull request for 'slv/add-dana':\n  \
            http://git.example.com/our-team/profile/pulls/new/slv/add-dana\n";
        for said in [github, gitlab, bitbucket, gitea] {
            let mut words = said.split_whitespace();
            let link = words.find(|word| word.starts_with("http")).unwrap();
            assert_eq!(find_link(said, "slv/add-dana").as_deref(), Some(link));
            // There are also other servers and hooks, and not every address is meant for this.
            let said = format!("Our rules: https://wiki.example.com/rules\n{said}");
            assert_eq!(find_link(&said, "slv/add-dana").as_deref(), Some(link));
            assert_eq!(find_link(&said, "slv/add-bob"), None);
        }
        let link = "https://github.com/our-team/profile/pull/new/slv/add-zo%C3%AB";
        assert_eq!(find_link(link, "slv/add-zoë").as_deref(), Some(link));
        assert_eq!(
            find_link("Processing changes: refs: 1, new: 1, done", "x"),
            None
        );
    }

    #[test]
    fn git_clone_commit_push_pull_round_trip_local() {
        let work = test_dir("git-profile");
        let bare_url = new_remote(&work);
        let config = git_config(&bare_url);
        let profile1 = work.join("profile1");
        setup_impl(profile1.to_str().unwrap(), &config, true, None).unwrap();
        assert!(profile1.join("seed.txt").is_file());
        // Make sure initial branch is main or switch if libgit2 picked master.
        let repo1 = open_repo(profile1.to_str().unwrap()).unwrap();
        if current_branch(&repo1).unwrap() != "main" {
            repo1.set_head("refs/heads/main").unwrap();
            repo1
                .checkout_head(Some(CheckoutBuilder::new().force()))
                .unwrap();
        }
        fs::write(profile1.join("environments.yaml"), "root: {}\n").unwrap();
        commit_impl(profile1.to_str().unwrap(), &config, "Add envs").unwrap();
        push_impl(profile1.to_str().unwrap(), &config, true, None).unwrap();

        let profile2 = work.join("profile2");
        setup_impl(profile2.to_str().unwrap(), &config, true, None).unwrap();
        let repo2 = open_repo(profile2.to_str().unwrap()).unwrap();
        if current_branch(&repo2).unwrap() != "main" {
            repo2.set_head("refs/heads/main").unwrap();
            repo2
                .checkout_head(Some(CheckoutBuilder::new().force()))
                .unwrap();
        }
        assert_eq!(read(profile2.join("environments.yaml")), "root: {}\n");

        // Update from profile1, push, then pull in profile2.
        fs::write(
            profile1.join("environments.yaml"),
            "root: {updated: true}\n",
        )
        .unwrap();
        commit_impl(profile1.to_str().unwrap(), &config, "Update envs").unwrap();
        push_impl(profile1.to_str().unwrap(), &config, true, None).unwrap();
        pull_impl(profile2.to_str().unwrap(), &config, true, None).unwrap();
        assert_eq!(
            read(profile2.join("environments.yaml")),
            "root: {updated: true}\n"
        );

        // What is gone in the repository goes away here too, and nobody brings it back.
        fs::rename(
            profile1.join("environments.yaml"),
            profile1.join("environments.yml"),
        )
        .unwrap();
        commit_impl(profile1.to_str().unwrap(), &config, "Rename envs").unwrap();
        push_impl(profile1.to_str().unwrap(), &config, true, None).unwrap();
        pull_impl(profile2.to_str().unwrap(), &config, true, None).unwrap();
        assert!(profile2.join("environments.yml").is_file());
        assert!(!profile2.join("environments.yaml").exists());

        // If the files can't be written, the next pull has to do that.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let set_mode = |mode| {
                fs::set_permissions(&profile2, fs::Permissions::from_mode(mode)).unwrap();
            };
            fs::write(profile1.join("environments.yml"), "root: {newest: true}\n").unwrap();
            // Some systems can replace a file in a protected folder, but none can add one.
            fs::write(profile1.join("README.md"), "# Our team\n").unwrap();
            commit_impl(profile1.to_str().unwrap(), &config, "Newest envs").unwrap();
            push_impl(profile1.to_str().unwrap(), &config, true, None).unwrap();
            set_mode(0o500);
            // The administrator may write everywhere.
            let is_protected = fs::write(profile2.join("probe"), "").is_err();
            let result = pull_impl(profile2.to_str().unwrap(), &config, true, None);
            assert_eq!(result.is_err(), is_protected);
            set_mode(0o700);
            pull_impl(profile2.to_str().unwrap(), &config, true, None).unwrap();
            let content = read(profile2.join("environments.yml"));
            assert_eq!(content, "root: {newest: true}\n");
            assert!(profile2.join("README.md").is_file());
        }
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn git_url_and_auth_validation_errors_are_clear() {
        let mut config = git_config("not-a-url");
        assert!(
            auth_for(&config, false, None)
                .unwrap_err()
                .contains("invalid git URL")
        );
        config.insert(
            CONFIG_REPO_KEY.to_string(),
            "https://example.com/repo.git".to_string(),
        );
        config.insert(CONFIG_HTTP_USER_KEY.to_string(), "user".to_string());
        assert!(
            auth_for(&config, false, None)
                .unwrap_err()
                .contains("both username and token")
        );
        config.insert(CONFIG_HTTP_TOKEN_KEY.to_string(), "token".to_string());
        assert!(matches!(
            auth_for(&config, false, None).unwrap(),
            GitAuth::Basic { .. }
        ));

        for url in ["git@example.com:a/b.git", "alice@example.com:b.git"] {
            assert!(validate_git_url(url, false).is_ok(), "{url}");
        }
        let config = git_config("ssh://git@example.com/repo.git");
        let err = check_ssh_agent(None, false).unwrap_err();
        assert!(err.contains("SSH_AUTH_SOCK is not set"));
        // Windows has other ways to find the agent.
        assert_eq!(auth_for(&config, false, None).is_ok(), cfg!(windows));
        let err = auth_for(&config, false, Some("/no/such/socket")).unwrap_err();
        assert!(err.contains("missing socket"));
        let mut config = git_config("git@example.com:org/repo.git");
        config.insert(
            CONFIG_SSH_KEY.to_string(),
            "-----BEGIN OPENSSH PRIVATE KEY-----\ninvalid\n-----END OPENSSH PRIVATE KEY-----"
                .to_string(),
        );
        assert!(
            auth_for(&config, false, None)
                .unwrap_err()
                .contains("failed to parse SSH key")
        );
        config.insert(CONFIG_SSH_KEY.to_string(), "not-a-key".to_string());
        assert!(
            auth_for(&config, false, None)
                .unwrap_err()
                .contains("failed to parse SSH key")
        );
        config.insert(
            CONFIG_SSH_KEY.to_string(),
            "-----BEGIN RSA PRIVATE KEY-----\naGVsbG8=\n-----END RSA PRIVATE KEY-----".to_string(),
        );
        assert!(
            auth_for(&config, false, None)
                .unwrap_err()
                .contains("failed to parse SSH key")
        );

        // The key itself can take the place of its file.
        let ed25519_key = r#"-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACAJyK1vmQ+iVg1OA637XVpGNsuTBdoAURF16lzM4GqLxwAAAJBEcc1KRHHN
SgAAAAtzc2gtZWQyNTUxOQAAACAJyK1vmQ+iVg1OA637XVpGNsuTBdoAURF16lzM4GqLxw
AAAECNiBZRzIgPR7+T3nngRuVj9wdGcucDC7yzackV9bdxBQnIrW+ZD6JWDU4DrftdWkY2
y5MF2gBREXXqXMzgaovHAAAACHNsdi10ZXN0AQIDBAU=
-----END OPENSSH PRIVATE KEY-----
"#;
        config.insert(CONFIG_SSH_KEY.to_string(), ed25519_key.to_string());
        match auth_for(&config, false, None).unwrap() {
            GitAuth::SshKey { key } => {
                assert_eq!(key, ed25519_key);
                assert!(Cred::ssh_key_from_memory("git", None, &key, None).is_ok());
            }
            other => panic!("expected inline SSH key auth, got {other:?}"),
        }
        // File-path form also works.
        let key_dir = test_dir("git-inline-key");
        let key_path = key_dir.join("id_ed25519");
        fs::write(&key_path, ed25519_key).unwrap();
        config.insert(
            CONFIG_SSH_KEY.to_string(),
            key_path.to_str().unwrap().to_string(),
        );
        assert!(matches!(
            auth_for(&config, false, None).unwrap(),
            GitAuth::SshKey { .. }
        ));
        let _ = fs::remove_dir_all(&key_dir);

        // Windows accepts the default OpenSSH agent pipe/Pageant fallback; the
        // Unix path still requires a reachable SSH_AUTH_SOCK.
        assert!(check_ssh_agent(None, true).is_ok());
        assert!(check_ssh_agent(Some(r"\\.\pipe\openssh-ssh-agent"), true).is_ok());
        assert!(check_ssh_agent(None, false).is_err());
        assert!(check_ssh_agent(Some("/no/such/socket"), false).is_err());
    }

    #[test]
    fn commit_uses_repo_config_and_explicit_config() {
        let work = test_dir("git-identity");
        let repo_path = work.join("repo");
        let repo = Repository::init(&repo_path).unwrap();
        drop(repo);
        let repo = open_repo(repo_path.to_str().unwrap()).unwrap();
        {
            let mut cfg = repo.config().unwrap();
            cfg.set_str("user.name", "Repo User").unwrap();
            cfg.set_str("user.email", "repo@example.com").unwrap();
        }
        drop(repo);
        fs::write(repo_path.join("file.txt"), "content").unwrap();
        let empty = BTreeMap::new();
        commit_impl(repo_path.to_str().unwrap(), &empty, "initial").unwrap();
        let repo = open_repo(repo_path.to_str().unwrap()).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.author().name().unwrap(), "Repo User");
        assert_eq!(head.author().email().unwrap(), "repo@example.com");
        drop(head);
        drop(repo);

        // Explicit profile committer values override repository config.
        fs::write(repo_path.join("file.txt"), "updated").unwrap();
        let explicit = BTreeMap::from([
            ("committer-name".to_string(), "Profile User".to_string()),
            (
                "committer-email".to_string(),
                "profile@example.com".to_string(),
            ),
        ]);
        commit_impl(repo_path.to_str().unwrap(), &explicit, "update").unwrap();
        let repo = open_repo(repo_path.to_str().unwrap()).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.author().name().unwrap(), "Profile User");
        assert_eq!(head.author().email().unwrap(), "profile@example.com");
        drop(head);
        drop(repo);
        let _ = fs::remove_dir_all(&work);
    }
}
