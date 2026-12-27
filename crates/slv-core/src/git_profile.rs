//! Git profile remote backed by libgit2 via the pure-Rust `git2` wrapper.
//!
//! Note: Gitoxide (`gix`) does not yet implement push/receive-pack, so libgit2
//! is used as the unavoidable native dependency for full clone/pull/push parity.

use crate::commons;
use git2::{
    Cred, CredentialType, FetchOptions, IndexAddOption, PushOptions, RemoteCallbacks, Repository,
    Signature, build::CheckoutBuilder,
};
use regex::Regex;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Once;

const CONNECT_TIMEOUT_MS: i32 = 10_000;
/// How long a server may say nothing at all.
const SERVER_TIMEOUT_MS: i32 = 60_000;

const GIT_URL_REGEX_PATTERN: &str = r"(?i)^(?:(https?|git|ssh)://[A-Za-z0-9_.@\-~:/]+\.git|git@[A-Za-z0-9_.\-]+:[A-Za-z0-9_./~\-]+\.git)$";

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

/// Without this, a server that never answers would stop SLV forever.
#[allow(unsafe_code)]
fn set_timeouts() {
    static DONE: Once = Once::new();
    // SAFETY: These are global settings, which nobody may read at the same time. Every use of the
    // network by libgit2 is in this module, and waits for this first.
    DONE.call_once(|| unsafe {
        let _ = git2::opts::set_server_connect_timeout_in_milliseconds(CONNECT_TIMEOUT_MS);
        let _ = git2::opts::set_server_timeout_in_milliseconds(SERVER_TIMEOUT_MS);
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

/// Whoever wants to use the network needs these, so this is also the place for the timeouts.
fn callbacks(auth: &GitAuth) -> RemoteCallbacks<'static> {
    set_timeouts();
    let auth = auth.clone();
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(move |_url, _username, allowed| match &auth {
        GitAuth::Basic { username, token } => {
            if allowed.contains(CredentialType::USER_PASS_PLAINTEXT) {
                Cred::userpass_plaintext(username, token)
            } else {
                Err(git2::Error::from_str(
                    "remote requested unsupported credential type",
                ))
            }
        }
        GitAuth::SshKey { key } => Cred::ssh_key_from_memory("git", None, key, None)
            .map_err(|e| git2::Error::from_str(&format!("failed to parse SSH key: {e}"))),
        GitAuth::SshAgent => Cred::ssh_key_from_agent("git")
            .map_err(|e| git2::Error::from_str(&format!("SSH agent authentication failed: {e}"))),
        GitAuth::None => Err(git2::Error::from_str("authentication required")),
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
        builder.branch(&branch);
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

fn pull_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
) -> Result<(), String> {
    let auth = auth_for(config, allow_file_url, ssh_auth_sock)?;
    let repo = open_repo(dir)?;
    let branch = current_branch(&repo)?;
    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    let mut remote = repo
        .find_remote("origin")
        .map_err(|e| format!("failed to find git remote origin: {e}"))?;
    let mut fetch_options = FetchOptions::new();
    fetch_options.remote_callbacks(callbacks(&auth));
    remote
        .fetch(&[refspec.as_str()], Some(&mut fetch_options), None)
        .map_err(map_git_error)?;
    let remote_ref = repo
        .find_reference(&format!("refs/remotes/origin/{branch}"))
        .map_err(map_git_error)?;
    let remote_commit = remote_ref.peel_to_commit().map_err(map_git_error)?;
    let head_commit = repo
        .head()
        .and_then(|h| h.peel_to_commit())
        .map_err(map_git_error)?;
    if head_commit.id() == remote_commit.id() {
        return Ok(());
    }
    let annotated = repo
        .reference_to_annotated_commit(&remote_ref)
        .map_err(map_git_error)?;
    let (analysis, _) = repo.merge_analysis(&[&annotated]).map_err(map_git_error)?;
    if analysis.is_up_to_date() {
        return Ok(());
    }
    if !analysis.is_fast_forward() {
        return Err(
            "non-fast-forward pull is not supported for profiles; resolve conflicts manually"
                .to_string(),
        );
    }
    // The files come first. If they can't be written, the next pull has to know that.
    let files = remote_commit.as_object();
    repo.checkout_tree(files, Some(CheckoutBuilder::new().force()))
        .map_err(map_git_error)?;
    let mut head_ref = repo.head().map_err(map_git_error)?;
    head_ref
        .set_target(remote_commit.id(), "pull: Fast-forward")
        .map_err(map_git_error)?;
    Ok(())
}

fn commit_impl(dir: &str, config: &BTreeMap<String, String>, message: &str) -> Result<(), String> {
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
    let parent = repo.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )
    .map_err(map_git_error)?;
    Ok(())
}

fn push_impl(
    dir: &str,
    config: &BTreeMap<String, String>,
    allow_file_url: bool,
    ssh_auth_sock: Option<&str>,
) -> Result<(), String> {
    let auth = auth_for(config, allow_file_url, ssh_auth_sock)?;
    let repo = open_repo(dir)?;
    let branch = current_branch(&repo)?;
    let mut remote = repo
        .find_remote("origin")
        .map_err(|e| format!("failed to find git remote origin: {e}"))?;
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let mut push_options = PushOptions::new();
    push_options.remote_callbacks(callbacks(&auth));
    remote
        .push(&[refspec.as_str()], Some(&mut push_options))
        .map_err(map_git_error)?;
    Ok(())
}

pub(crate) fn setup(dir: &str, config: &BTreeMap<String, String>) -> Result<(), String> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    setup_impl(dir, config, false, sock.as_deref())
}

pub(crate) fn pull(dir: &str, config: &BTreeMap<String, String>) -> Result<(), String> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    pull_impl(dir, config, false, sock.as_deref())
}

pub(crate) fn push(
    dir: &str,
    config: &BTreeMap<String, String>,
    message: &str,
) -> Result<(), String> {
    let sock = std::env::var("SSH_AUTH_SOCK").ok();
    commit_impl(dir, config, message)?;
    push_impl(dir, config, false, sock.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn git_clone_commit_push_pull_round_trip_local() {
        let work = test_dir("git-profile");
        let bare_path = work.join("remote.git");
        Repository::init_bare(&bare_path).unwrap();
        let bare_url = format!("file://{}", bare_path.to_str().unwrap());

        // Seed an initial commit directly in a bootstrap clone.
        let seed_path = work.join("seed");
        let mut init_opts = git2::RepositoryInitOptions::new();
        init_opts.initial_head("main");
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
        assert_eq!(
            fs::read_to_string(profile2.join("environments.yaml")).unwrap(),
            "root: {}\n"
        );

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
            fs::read_to_string(profile2.join("environments.yaml")).unwrap(),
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
            fs::write(profile1.join("settings.yaml"), "allowChanges: true\n").unwrap();
            commit_impl(profile1.to_str().unwrap(), &config, "Newest envs").unwrap();
            push_impl(profile1.to_str().unwrap(), &config, true, None).unwrap();
            set_mode(0o500);
            // The administrator may write everywhere.
            let is_protected = fs::write(profile2.join("probe"), "").is_err();
            let result = pull_impl(profile2.to_str().unwrap(), &config, true, None);
            assert_eq!(result.is_err(), is_protected);
            set_mode(0o700);
            pull_impl(profile2.to_str().unwrap(), &config, true, None).unwrap();
            let content = fs::read_to_string(profile2.join("environments.yml")).unwrap();
            assert_eq!(content, "root: {newest: true}\n");
            assert!(profile2.join("settings.yaml").is_file());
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

        let config = git_config("ssh://git@example.com/repo.git");
        let err = auth_for(&config, false, None).unwrap_err();
        assert!(err.contains("SSH_AUTH_SOCK is not set"));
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

        // Inline OpenSSH ed25519 key content works like Go's ssh.ParsePrivateKey
        // and libssh2's memory credential support.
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
