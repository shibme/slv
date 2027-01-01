//! What scripts and pipelines rely on: options, output, exit codes, and what happens to files.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// A place of its own for each test, with an environment that can open its vaults.
struct Lab {
    dir: PathBuf,
    public_key: String,
    secret_key: String,
}

impl Lab {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("work")).unwrap();
        let mut lab = Lab {
            dir: fs::canonicalize(dir).unwrap(),
            public_key: String::new(),
            secret_key: String::new(),
        };
        (lab.public_key, lab.secret_key) = lab.new_env("lab");
        lab
    }

    /// The public and the secret key of a new environment.
    fn new_env(&self, name: &str) -> (String, String) {
        let args = ["env", "new", "service", "direct", "--ecc", "--name", name];
        let text = self.ok(&args);
        let value = |label| {
            let line = text.lines().find_map(|line| line.strip_prefix(label));
            line.unwrap().trim().to_string()
        };
        (value("Public Key:"), value("Secret Key:"))
    }

    fn command(&self, args: &[&str]) -> Command {
        self.program(env!("CARGO_BIN_EXE_slv"), args)
    }

    fn program(&self, program: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(self.dir.join("work"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.dir.join("home"))
            .env("SLV_APP_DATA_DIR", self.dir.join("app"))
            .env("KUBECONFIG", self.dir.join("no-kubeconfig"))
            .stdin(Stdio::null());
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        if !self.secret_key.is_empty() {
            command.env("SLV_ENV_SECRET_KEY", &self.secret_key);
        }
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn run_with_input(&self, args: &[&str], input: &[u8]) -> Output {
        let mut command = self.command(args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    /// Expects success and returns the result.
    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Expects success without a result, and returns what SLV says about it.
    #[track_caller]
    fn done(&self, args: &[&str]) -> String {
        self.ends_with(0, args)
    }

    #[track_caller]
    fn fails(&self, args: &[&str]) -> String {
        self.ends_with(1, args)
    }

    /// Expects this exit code and no result, and returns the message.
    #[track_caller]
    fn ends_with(&self, code: i32, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        assert_eq!(output.stdout, b"", "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    #[track_caller]
    fn git(&self, args: &[&str]) -> String {
        let mut command = self.program("git", args);
        // Nobody's own settings may matter here.
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        let output = command.output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    /// Commits everything at a minute of the first day of 2026, and returns the ID.
    #[track_caller]
    fn commit(&self, author: &str, minute: u32, message: &str) -> String {
        self.git(&["add", "--all"]);
        let name = format!("user.name={author}");
        let date = format!("2026-01-01T12:{minute:02}:00+00:00");
        self.git(&[
            "-c",
            &name,
            "-c",
            "user.email=who@example.com",
            "commit",
            "--quiet",
            "--date",
            &date,
            "--message",
            message,
        ]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join("work").join(name)
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.path(name), content).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// How SLV shows a key where nobody needs the whole.
fn short_key(key: &str) -> String {
    format!("{}…{}", &key[..12], &key[key.len() - 4..])
}

/// The cells of a table, which begin in every line where their titles do.
fn cells(table: &str) -> Vec<Vec<String>> {
    let titles = table.lines().next().unwrap();
    let begins = titles.char_indices().filter(|(place, ch)| {
        let before = titles[..*place].chars().last().unwrap_or(' ');
        *ch != ' ' && before == ' '
    });
    let begins: Vec<usize> = begins.map(|(place, _)| place).collect();
    let rows = table.lines().map(|line| {
        let line: Vec<char> = line.chars().collect();
        let ends = begins.iter().skip(1).copied().chain([usize::MAX]);
        let cells = begins.iter().zip(ends).map(|(&begin, end)| {
            let cell = &line[begin.min(line.len())..end.min(line.len())];
            cell.iter().collect::<String>().trim().to_string()
        });
        cells.collect()
    });
    rows.collect()
}

type Requests = Arc<Mutex<Vec<String>>>;

/// A web server for one test. Returns its address and the requests that it gets.
fn serve(
    answer: impl Fn(&str) -> (u16, String, String) + Send + Sync + 'static,
) -> (String, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let requests = Requests::default();
    let (seen, answer) = (requests.clone(), Arc::new(answer));
    let handle = move |mut stream: TcpStream| {
        let mut request = String::new();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        while reader.read_line(&mut request).is_ok_and(|read| read > 2) {}
        if request.is_empty() {
            return;
        }
        seen.lock().unwrap().push(request.clone());
        let path = request.split(' ').nth(1).unwrap_or_default();
        let (status, headers, body) = answer(path);
        let length = body.len();
        let _ = write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nConnection: close\r\n{headers}\r\n{body}"
        );
        let _ = stream.read(&mut [0]);
    };
    thread::spawn(move || {
        for stream in listener.incoming() {
            let handle = handle.clone();
            thread::spawn(move || handle(stream.unwrap()));
        }
    });
    (address, requests)
}

fn answer_with(body: &'static str) -> impl Fn(&str) -> (u16, String, String) + Send + Sync {
    move |path| match path {
        "/environments.yaml" => (200, String::new(), body.to_string()),
        _ => (404, String::new(), String::new()),
    }
}

// ---------------------------------------------------------------- profiles

#[test]
fn only_profiles_can_be_deleted_as_profiles() {
    let lab = Lab::new("profile-delete");
    let victim = lab.dir.join("victim");
    fs::create_dir(&victim).unwrap();
    fs::write(victim.join("file"), "important").unwrap();
    lab.ok(&["profile", "list"]);
    for name in [
        victim.to_str().unwrap(),
        "../../victim",
        "../profiles/../../victim",
        "..",
        ".",
        "",
        "unknown",
    ] {
        for command in ["rm", "activate"] {
            let message = lab.ends_with(3, &["profile", command, "--name", name]);
            assert!(message.starts_with("error: there is no "), "{message}");
        }
    }
    assert!(victim.join("file").exists());
    assert!(lab.dir.join("app/profiles").exists());
}

#[test]
fn the_name_of_a_profile_is_one_part_of_a_path() {
    let lab = Lab::new("profile-names");
    let (url, requests) = serve(answer_with("environments: {}\n"));
    let create = |name: &str| {
        let args = ["profile", "new", "http", "--name", name, "--url", &url];
        lab.run(&args)
    };
    let absolute = lab.dir.join("outside");
    for name in [
        "",
        ".",
        "..",
        "../outside",
        "a/b",
        "a\\b",
        "C:",
        "a\nb",
        absolute.to_str().unwrap(),
    ] {
        let output = create(name);
        let message = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(message.contains("invalid profile name"), "{message}");
    }
    assert!(requests.lock().unwrap().is_empty());
    assert!(!absolute.exists() && !lab.dir.join("app/outside").exists());

    for name in ["team", "my team", "a.b-c_d", "Équipe"] {
        assert!(create(name).status.success(), "{name}");
        let message = String::from_utf8_lossy(&create(name).stderr).into_owned();
        assert_eq!(
            message,
            format!("error: there is a profile {name} already\n")
        );
    }
    assert_eq!(
        lab.ok(&["profile", "list"]),
        "a.b-c_d\nmy team\nteam\nÉquipe\n"
    );
    // The first one became the active one, so it can't be deleted.
    let message = lab.fails(&["profile", "rm", "--name", "team"]);
    assert!(message.contains("active profile"), "{message}");
    lab.ok(&["profile", "rm", "--name", "my team"]);
    assert!(!lab.dir.join("app/profiles/my team").exists());
}

/// What a server says at the moment, which can change.
fn changing_answer() -> (Arc<Mutex<String>>, String) {
    let answer = Arc::new(Mutex::new(String::new()));
    let current = answer.clone();
    let (url, _) = serve(move |path| {
        let body = current.lock().unwrap().clone();
        match (path, body.is_empty()) {
            (_, true) => (503, String::new(), String::new()),
            ("/environments.yaml", _) => (200, String::new(), body),
            _ => (404, String::new(), String::new()),
        }
    });
    (answer, url)
}

#[test]
fn a_profile_can_be_used_without_its_server() {
    let lab = Lab::new("offline");
    let (root, _) = lab.new_env("recovery");
    let (bob, _) = lab.new_env("bob");
    let environment =
        |key: &str, name: &str| format!("{{publicKey: {key}, name: {name}, type: service}}");
    let manifest = format!(
        "root: {}\nenvironments:\n  {bob}: {}\n",
        environment(&root, "recovery"),
        environment(&bob, "bob")
    );
    let (answer, url) = changing_answer();
    let create = ["profile", "new", "http", "--name", "team", "--url", &url];
    let message = lab.fails(&create);
    assert!(
        message.contains("the server has answered with 503"),
        "{message}"
    );
    *answer.lock().unwrap() = manifest;
    lab.ok(&[&create[..], &["--sync-interval", "0s"]].concat());
    let readers = |vault: &str| lab.read(vault).matches("SLV_EWK_").count();

    // Neither a server that is down nor a page to sign in takes the place of the copy.
    for (number, problem) in ["", "<!DOCTYPE html><html>", "Please sign in", "a: b: c"]
        .iter()
        .enumerate()
    {
        *answer.lock().unwrap() = problem.to_string();
        let output = lab.run(&["env", "ls"]);
        assert!(output.status.success(), "{problem}: {output:?}");
        let found = String::from_utf8(output.stdout).unwrap();
        assert!(found.contains("bob") && !found.contains("html"), "{found}");
        let message = String::from_utf8(output.stderr).unwrap();
        assert_eq!(message.matches("warning:").count(), 1, "{message}");
        assert!(
            message.contains("the profile team can't be updated, so its copy from 2"),
            "{message}"
        );

        let vault = format!("v{number}.slv.yaml");
        lab.ok(&["vault", "new", "-v", &vault, "-k", &lab.public_key]);
        assert_eq!(readers(&vault), 2, "the root environment is missing");
        lab.ok(&["vault", "access", "grant", "-v", &vault, "-s", "bob"]);
        assert_eq!(readers(&vault), 3);

        // Whoever wants to have the latest state has to know that there is none.
        let message = lab.fails(&["profile", "sync"]);
        assert!(!message.contains("warning:"), "{message}");
    }

    // Nobody can say who the root environment is, so there is no vault without it.
    let copy = "app/profiles/team/data/environments.yaml";
    fs::write(lab.dir.join(copy), "root: [\n").unwrap();
    let message = lab.fails(&["vault", "new", "-v", "x", "-k", &lab.public_key]);
    assert!(
        message.contains("the root environment can't be read"),
        "{message}"
    );
    assert!(!lab.path("x.slv.yaml").exists());
    // For this, it doesn't matter.
    lab.ok(&["vault", "access", "rm", "-v", "v0.slv.yaml", "-k", &bob]);
}

/// Everything that gives access has to follow the rule of the team, and nothing else may care.
#[test]
fn a_team_can_keep_its_vaults_for_itself() {
    let lab = Lab::new("team-rule");
    let [root, bob, stranger, other] =
        ["recovery", "bob", "stranger", "other"].map(|name| lab.new_env(name).0);
    let [stranger_in_short, other_in_short] = [&stranger, &other].map(|key| short_key(key));
    let entry = |key: &str, name: &str| format!("{{publicKey: {key}, name: {name}, type: user}}");
    let list = format!(
        "root: {}\nenvironments:\n  {bob}: {}\n",
        entry(&root, "recovery"),
        entry(&bob, "bob")
    );
    let rules = Arc::new(Mutex::new("accessOnlyForTeam: block\n"));
    let current = rules.clone();
    let (url, _) = serve(move |path| match path {
        "/environments.yaml" => (200, String::new(), list.clone()),
        "/settings.yaml" => (200, String::new(), current.lock().unwrap().to_string()),
        _ => (404, String::new(), String::new()),
    });
    let own = ["-k", &lab.public_key];
    // Before there is a rule, somebody has got access who isn't in the team.
    lab.done(&[&["vault", "new", "-v", "old", "-k", &stranger], &own[..]].concat());
    lab.done(&[
        "vault",
        "put",
        "-v",
        "old.slv.yaml",
        "-n",
        "A",
        "--value",
        "b",
    ]);

    let create = ["profile", "new", "http", "--name", "team", "--url", &url];
    assert_eq!(
        lab.done(&[&create[..], &["--sync-interval", "0s"]].concat()),
        "Added the profile team, which is active now\nOnly its environments get access to vaults.\n"
    );
    let advice =
        "  If you are sure whose key it is, add it to the profile first, with `slv env add`.\n";
    let refusal = |who: &str| {
        format!(
            "error: {who} not in the profile team, and only its environments get access\n{advice}"
        )
    };
    let new = ["vault", "new", "-v", "shop"];
    assert_eq!(
        lab.fails(&[&new[..], &["-s", "bob", "-k", &stranger]].concat()),
        refusal(&format!("{stranger_in_short} is"))
    );
    // Nobody is an exception, not even the one who gives access.
    let own_file = lab.dir.join("app/.self");
    let own_env = format!("publicKey: {other}\nname: alice\ntype: user\n");
    fs::write(&own_file, own_env).unwrap();
    assert_eq!(
        lab.fails(&[&new[..], &["-s", "bob", "--env-self"]].concat()),
        refusal("alice is")
    );
    fs::remove_file(own_file).unwrap();
    assert!(!lab.path("shop.slv.yaml").exists());
    lab.done(&[&new[..], &["-s", "bob"]].concat());
    let readers = |vault: &str| lab.read(vault).matches("SLV_EWK_").count();
    assert_eq!(readers("shop.slv.yaml"), 2);

    let before = lab.read("old.slv.yaml");
    let grant = ["vault", "access", "grant", "-v", "old.slv.yaml"];
    assert_eq!(
        lab.fails(&[&grant[..], &["-k", &other]].concat()),
        refusal(&format!("{other_in_short} is"))
    );
    assert_eq!(lab.read("old.slv.yaml"), before);
    // This changes nothing for the stranger, but the root environment gets access now.
    assert_eq!(
        lab.done(&[&grant[..], &["-k", &stranger], &own].concat()),
        "recovery can read old.slv.yaml now\n"
    );
    lab.done(&[&grant[..], &["-s", "bob"]].concat());
    assert_eq!(readers("old.slv.yaml"), 4);
    assert_eq!(
        lab.done(&[
            "vault",
            "access",
            "rm",
            "-v",
            "old.slv.yaml",
            "-k",
            &stranger
        ])
        .lines()
        .next(),
        Some(&*format!(
            "{stranger_in_short} can't read old.slv.yaml any more"
        ))
    );
    assert_eq!(
        lab.fails(&[&grant[..], &["-k", &stranger, "-k", &other]].concat()),
        refusal(&format!("{stranger_in_short} and {other_in_short} are"))
    );

    *rules.lock().unwrap() = "accessOnlyForTeam: warn\n";
    assert_eq!(
        lab.done(&["profile", "sync"]),
        "Updated the profile team\nSLV warns if others get access to vaults.\n"
    );
    assert_eq!(
        lab.done(&[&grant[..], &["-k", &other]].concat()),
        format!(
            "{other_in_short} can read old.slv.yaml now\n\
             warning: {other_in_short} is not in the profile team, although only its environments should get access\n"
        )
    );

    // Nobody should believe in a rule that doesn't work.
    *rules.lock().unwrap() = "accessOnlyforTeam: block\n";
    assert_eq!(
        lab.done(&["profile", "sync"]),
        "Updated the profile team\nwarning: the file settings.yaml of the profile team has something in it \
         that this version of SLV doesn't know: accessOnlyforTeam\n"
    );
    *rules.lock().unwrap() = "accessOnlyForTeam: true\n";
    let error = "error: the file settings.yaml of the profile team can't be used: accessOnlyForTeam has to be block or warn\n";
    assert_eq!(
        lab.fails(&["profile", "sync"]),
        format!("Updated the profile team\n{error}")
    );
    assert_eq!(lab.fails(&[&grant[..], &["-k", &stranger]].concat()), error);
    let get = ["vault", "get", "-v", "old.slv.yaml", "-n", "A"];
    assert_eq!(lab.ok(&get), "b\n");
    let copy = [&create[..3], &["--name", "copy", "--url", &url]].concat();
    let message = lab.done(&copy);
    let warning = error.replace("error:", "warning:").replace("team", "copy");
    assert!(message.starts_with("Added the profile copy\n"), "{message}");
    assert!(message.ends_with(&warning), "{message}");

    *rules.lock().unwrap() = "";
    assert_eq!(lab.done(&["profile", "sync"]), "Updated the profile team\n");
    lab.done(&[&grant[..], &["-k", &stranger]].concat());
}

#[test]
fn a_profile_that_is_being_made_is_left_alone() {
    let lab = Lab::new("profile-parallel");
    let go_on = Arc::new(AtomicBool::new(false));
    let may_answer = go_on.clone();
    let (url, requests) = serve(move |_| {
        while !may_answer.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(5));
        }
        (404, String::new(), String::new())
    });
    let args = ["profile", "new", "http", "--name", "slow", "--url", &url];
    let mut creation = lab.command(&args).stdout(Stdio::null()).spawn().unwrap();
    let started = Instant::now();
    while requests.lock().unwrap().is_empty() {
        let is_late = started.elapsed() > Duration::from_secs(60);
        assert!(!is_late, "the command doesn't ask the server");
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(lab.ok(&["profile", "list"]), "");
    let folder = lab.dir.join("app/profiles/slow");
    assert!(folder.exists(), "another process has removed the folder");
    // Somebody else can't take the same name in the meantime.
    let message = lab.fails(&args);
    assert!(message.contains("a profile slow already"), "{message}");
    go_on.store(true, Ordering::Relaxed);
    assert!(creation.wait().unwrap().success());
    assert_eq!(lab.ok(&["profile", "list"]), "slow\n");

    // But if nobody is at it any more, nothing is left of it.
    let interrupted = lab.dir.join("app/profiles/interrupted");
    fs::create_dir_all(interrupted.join("data")).unwrap();
    assert_eq!(lab.ok(&["profile", "list"]), "slow\n");
    assert!(!interrupted.exists());
}

// ------------------------------------------------------------------ vaults

#[test]
fn a_vault_with_plain_values_in_its_metadata_is_reported_until_it_is_changed() {
    let lab = Lab::new("copied-secret");
    let vault = ["-v", "v.slv.yaml"];
    let with = |args: &[&'static str]| [args, &vault].concat();
    lab.ok(&["vault", "new", "-v", "v.slv.yaml", "-k", &lab.public_key]);
    let put = with(&["vault", "put", "-n", "A", "--value", "1"]);
    lab.ok(&put);
    let applied = r#"{"kind":"Secret","data":{"PASSWORD":"aHVudGVyMg=="}}"#;
    let old = lab.read("v.slv.yaml").replace(
        "    annotations:\n",
        &format!(
            "    annotations:\n        kubectl.kubernetes.io/last-applied-configuration: '{applied}'\n"
        ),
    );
    assert!(old.contains(applied));
    lab.write("v.slv.yaml", old);

    let get = with(&["vault", "get", "-n", "A"]);
    let output = lab.run(&get);
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(message.starts_with("warning: v.slv.yaml contains the values of a Kubernetes secret"));
    assert_eq!(output.stdout, b"1\n");
    lab.ok(&with(&["vault", "update"]));
    assert!(!lab.read("v.slv.yaml").contains("last-applied"));
    assert_eq!(lab.run(&get).stderr, b"");
}

// ------------------------------------------------------------------ options

/// Scripts that were written for v0.25 and older, before SLV was written anew.
#[test]
fn options_can_be_written_in_every_way_that_worked_before() {
    let lab = Lab::new("option-styles");
    let key = lab.public_key.clone();
    let (other_key, _) = lab.new_env("other");
    let keys = format!("{key},{other_key}");
    let public_key_of = |args: &[&str]| {
        let text = lab.ok(args);
        let line = text.lines().find(|line| line.starts_with("Public Key:"));
        line.unwrap().len()
    };
    let service = ["env", "new", "service", "direct", "--name", "x"];
    let quantum_safe = public_key_of(&service);
    let classic = public_key_of(&[&service[..], &["--ecc"]].concat());
    assert!(classic < quantum_safe);
    for (args, expected) in [
        (
            &["env", "new", "-q", "service", "direct", "--name=x"][..],
            quantum_safe,
        ),
        (
            &["env", "new", "-q=false", "service", "direct", "-n=x"],
            classic,
        ),
        (
            &[
                "env",
                "new",
                "service",
                "direct",
                "--name",
                "x",
                "--ecc=true",
            ],
            classic,
        ),
        (
            &[
                "env",
                "new",
                "service",
                "direct",
                "--name",
                "x",
                "--ecc=false",
            ],
            quantum_safe,
        ),
        (
            &[
                "env",
                "new",
                "service",
                "direct",
                "--name",
                "x",
                "--quantum-safe=F",
            ],
            classic,
        ),
        (
            &[
                "env", "new", "service", "direct", "--name", "x", "-q", "false",
            ],
            classic,
        ),
        (
            &[
                "env",
                "new",
                "service",
                "--name",
                "x",
                "direct",
                "--add=false",
            ],
            quantum_safe,
        ),
    ] {
        assert_eq!(public_key_of(args), expected, "{args:?}");
    }

    let text = lab.ok(&[&service[..], &["--tags", "a,b", "-t", " c ,", "--ecc"]].concat());
    assert!(text.contains("Tags:            a, b, c\n"), "{text}");

    lab.ok(&["vault", "new", "-v", "v.slv.yaml", "-k", &keys]);
    let accessors = lab.ok(&["vault", "-v", "v.slv.yaml"]);
    assert!(accessors.contains(&key) && accessors.contains(&other_key));
    let get = |name: &str| lab.ok(&["vault", "get", "-v", "v.slv.yaml", "-n", name]);
    for (args, expected) in [
        (&["put", "-v=v.slv.yaml", "-n=A", "--value=1"][..], "1\n"),
        (
            &[
                "put",
                "-vv.slv.yaml",
                "-nA",
                "--value",
                "-5",
                "--force=true",
            ],
            "-5\n",
        ),
        (
            &[
                "put",
                "-v",
                "v.slv.yaml",
                "-n",
                "A",
                "--value",
                "--x",
                "--force",
            ],
            "--x\n",
        ),
        (
            &[
                "put",
                "-v",
                "nope",
                "-v",
                "v.slv.yaml",
                "-n",
                "A",
                "--value",
                "2",
                "--value",
                "3",
                "--force",
            ],
            "3\n",
        ),
    ] {
        lab.ok(&[&["vault"], args].concat());
        assert_eq!(get("A"), expected, "{args:?}");
    }
    let output = lab.ok(&[
        "vault",
        "get",
        "-v",
        "v.slv.yaml",
        "-n",
        "A",
        "--base64=false",
    ]);
    assert_eq!(output, "3\n");

    for name in ["B", "C"] {
        lab.ok(&[
            "vault",
            "put",
            "-v",
            "v.slv.yaml",
            "-n",
            name,
            "--value",
            "x",
        ]);
    }
    let message = lab.done(&["vault", "rm", "-v", "v.slv.yaml", "-n", "A,B"]);
    assert_eq!(message, "Removed A and B from v.slv.yaml\n");
    assert_eq!(
        lab.ok(&["vault", "get", "-v", "v.slv.yaml", "--format", "envar"]),
        "C=\"x\"\n"
    );

    // The arguments of a command aren't for SLV.
    let run = [
        "vault",
        "run",
        "-v",
        "v.slv.yaml",
        "echo",
        "-q",
        "false",
        "--force=true",
    ];
    assert_eq!(lab.ok(&run), "-q false --force=true\n");

    // In front of the command, they are for SLV, also without a space.
    for options in [
        &["-v=v.slv.yaml", "echo", "-v=x", "-cy"][..],
        &["-vv.slv.yaml", "echo", "-v=x", "-cy"],
        &["-v=v.slv.yaml", "-c=echo -v=x -cy"],
        &["-vv.slv.yaml", "-cecho -v=x -cy"],
        &["-v", "v.slv.yaml", "--", "echo", "-v=x", "-cy"],
    ] {
        let output = lab.ok(&[&["vault", "run"], options].concat());
        assert_eq!(output, "-v=x -cy\n", "{options:?}");
    }
    let message = lab.ends_with(2, &["vault", "run", "-v", "v.slv.yaml", "--nope", "echo"]);
    assert!(
        message.contains("unexpected argument '--nope'"),
        "{message}"
    );

    let help = lab.ok(&["vault", "put", "--help"]);
    assert!(
        help.contains("--force  ") && !help.contains("--force["),
        "{help}"
    );
    let message = lab.ends_with(2, &["vault", "put", "-v", "v.slv.yaml", "--force=maybe"]);
    assert!(message.contains("use true or false"), "{message}");
}

// ------------------------------------------------------------------- output

fn lab_with_vault(name: &str, items: &[(&str, &[u8])]) -> Lab {
    let lab = Lab::new(name);
    lab.ok(&[
        "vault",
        "new",
        "-v",
        "v.slv.yaml",
        "-k",
        &lab.public_key,
        "--ecc",
    ]);
    for (name, value) in items {
        let args = [
            "vault",
            "put",
            "-v",
            "v.slv.yaml",
            "-n",
            name,
            "--value",
            "-",
        ];
        assert!(lab.run_with_input(&args, value).status.success());
    }
    lab
}

#[test]
fn values_are_printed_as_they_are() {
    let items: &[(&str, &[u8])] = &[
        ("BINARY", b"\x00\xff\xfe\x1b[2J"),
        ("QUOTED", b"a\"b\\c\n"),
        ("TEXT", b"p\xc3\xa4ss"),
    ];
    let lab = lab_with_vault("get", items);
    let get = |args: &[&str]| {
        let output = lab.run(&[&["vault", "get", "-v", "v.slv.yaml"], args].concat());
        assert!(output.status.success(), "{args:?}: {output:?}");
        (output.stdout, String::from_utf8(output.stderr).unwrap())
    };
    for (name, value) in items {
        assert_eq!(get(&["-n", name]).0, [value, &b"\n"[..]].concat());
    }
    assert_eq!(get(&["-n", "QUOTED", "--base64"]).0, b"YSJiXGMK\n");
    let expected =
        b"BINARY=\"\x00\xff\xfe\x1b[2J\"\nQUOTED=\"a\\\"b\\\\c\n\"\nTEXT=\"p\xc3\xa4ss\"\n";
    for format in ["envar", "envars", "env", ".env", "ENVAR"] {
        assert_eq!(get(&["--format", format]).0, expected, "{format}");
    }
    let (values, warning) = get(&["--format", "env", "--with-metadata"]);
    assert_eq!(values, expected);
    assert!(
        warning.starts_with("warning: --with-metadata only"),
        "{warning}"
    );
    let json = |args: &[&str]| get(&[&["-n", "TEXT", "--format"], args].concat()).0;
    assert_eq!(
        json(&["json"]),
        "{\n  \"TEXT\": \"p\u{e4}ss\"\n}\n".as_bytes()
    );
    assert_eq!(json(&["JSON"]), json(&["json"]));
    assert_eq!(json(&["yaml"]), "TEXT: p\u{e4}ss\n\n".as_bytes());
    assert_eq!(json(&["yml", "--base64"]), b"TEXT: cMOkc3M=\n\n");

    // YAML can hold bytes, so nothing gets lost, also on the way into another vault.
    let yaml = get(&["--format", "yaml"]).0;
    assert_eq!(
        String::from_utf8(yaml.clone()).unwrap(),
        "BINARY: !!binary AP/+G1sySg==\nQUOTED: \"a\\\"b\\\\c\\n\"\nTEXT: p\u{e4}ss\n\n"
    );
    lab.write("values.yaml", yaml);
    lab.ok(&["vault", "new", "-v", "w.slv.yaml", "-k", &lab.public_key]);
    lab.ok(&["vault", "put", "-v", "w.slv.yaml", "--file", "values.yaml"]);
    for (name, value) in items {
        let output = lab.run(&["vault", "get", "-v", "w.slv.yaml", "-n", name]);
        assert_eq!(output.stdout, [value, &b"\n"[..]].concat(), "{name}");
    }
    let details = get(&["-n", "BINARY", "--format", "yaml", "--with-metadata"]).0;
    let details = String::from_utf8(details).unwrap();
    assert!(
        details.starts_with("BINARY:\n    encryptedAt: ")
            && details.ends_with("\n    value: !!binary AP/+G1sySg==\n\n"),
        "{details}"
    );

    let mut command = lab.command(&[
        "vault",
        "get",
        "-v",
        "v.slv.yaml",
        "--format",
        "json",
        "--with-metadata",
    ]);
    let output = command.env("TZ", "UTC").output().unwrap();
    let items: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(items["TEXT"]["value"], "p\u{e4}ss");
    let time = items["TEXT"]["encryptedAt"].as_str().unwrap();
    assert!(cfg!(windows) || time.ends_with('Z'), "{time}");

    assert_eq!(
        get(&["-n", "TEXT", "--format", ""]).0,
        "p\u{e4}ss\n".as_bytes()
    );
    let args = ["vault", "get", "-v", "v.slv.yaml", "--format", "bogus"];
    assert_eq!(
        lab.ends_with(2, &args),
        "error: there is no format \"bogus\"\n  Use json, yaml or envar.\n"
    );
    let message = lab.ends_with(3, &["vault", "get", "-v", "v.slv.yaml", "-n", "NOPE"]);
    assert_eq!(message, "error: there is no secret NOPE in v.slv.yaml\n");
}

#[test]
fn nobody_can_control_the_terminal_with_a_name_or_a_value() {
    let lab = lab_with_vault(
        "escapes",
        &[
            ("EVIL", b"\x1b]52;c;ZXZpbA==\x07\x1b[2J"),
            ("PEM", b"one\ntwo\n"),
        ],
    );
    let table = lab.ok(&["vault", "-v", "v.slv.yaml"]);
    assert!(!table.contains('\x1b'), "{table}");
    assert!(
        table.contains("\\u{1b}]52;c;ZXZpbA==\\u{7}\\u{1b}[2J"),
        "{table}"
    );
    let lines: Vec<&str> = table
        .lines()
        .filter(|line| line.contains("one") || line.contains("two"))
        .collect();
    assert!(lines[0].starts_with("PEM    one "), "{table}");
    assert_eq!(lines[1], "       two", "{table}");

    let name = "x\x1b[31m\nPublic Key: FAKE";
    let text = lab.ok(&["env", "new", "service", "direct", "--ecc", "--name", name]);
    assert!(
        text.contains("Name:            x\\u{1b}[31m\\nPublic Key: FAKE\n"),
        "{text}"
    );
    let definition = text
        .lines()
        .find_map(|line| line.strip_prefix("Env Definition: "))
        .unwrap();
    let shown = lab.ok(&["env", "show", "-e", definition.trim()]);
    assert!(
        !shown.contains('\x1b') && !shown.contains("\nPublic Key: FAKE"),
        "{shown}"
    );
    let message = lab.ends_with(
        3,
        &["vault", "get", "-v", "\x1b[2J.slv.yaml", "-n", "\x1b[2J"],
    );
    assert!(!message.contains('\x1b'), "{message}");

    // Only a script can have a reason to want colors without a terminal.
    let mut command = lab.command(&["vault", "-v", "v.slv.yaml"]);
    let colored = command.env("FORCE_COLOR", "1").output().unwrap().stdout;
    assert!(
        String::from_utf8(colored)
            .unwrap()
            .contains("\x1b[1mNAME\x1b[0m")
    );
}

/// A script gets the result from stdout, and nothing else.
#[test]
fn only_results_go_to_stdout() {
    let lab = Lab::new("streams");
    lab.done(&["vault", "new", "-v", "v.slv.yaml", "-k", &lab.public_key]);
    let vault = |args: &[&'static str]| [&["vault", "-v", "v.slv.yaml"], args].concat();
    lab.write(".env", "B=1\nC=2\n");
    lab.write("empty.env", "\n");
    for (args, message) in [
        (
            &["put", "-n", "A", "--value", "1"][..],
            "Added A to v.slv.yaml\n",
        ),
        (
            &["put", "-n", "A", "--value", "2", "--force"],
            "Replaced A in v.slv.yaml\n",
        ),
        (
            &["put", "--file", ".env"],
            "Imported 2 secrets from .env into v.slv.yaml\n",
        ),
        (
            &["put", "--file", "empty.env"],
            "There is nothing to import from empty.env.\n",
        ),
        (&["update", "--name", "shop"], "Updated v.slv.yaml\n"),
        (&["update"], "There was nothing to change in v.slv.yaml.\n"),
        // Whoever only wants to hear about problems doesn't even get this.
        (
            &["put", "-n", "A", "--value", "3", "--force", "--quiet"],
            "",
        ),
        (&["rm", "-n", "B", "--quiet"], ""),
    ] {
        assert_eq!(lab.done(&vault(args)), message, "{args:?}");
    }

    // Nothing changes as long as something is wrong, and that is never quiet.
    let before = lab.read("v.slv.yaml");
    let message = lab.fails(&vault(&["put", "--file", ".env", "--quiet"]));
    assert_eq!(
        message,
        "error: C is already in v.slv.yaml\n  Add --force to replace what is there.\n"
    );
    let message = lab.fails(&vault(&["put", "-n", "A", "--value", "4"]));
    assert_eq!(
        message,
        "error: A is already in v.slv.yaml\n  Add --force to replace it.\n"
    );
    let message = lab.ends_with(3, &vault(&["rm", "-n", "A", "-n", "B", "--quiet"]));
    assert_eq!(
        message,
        "error: there is no secret B in v.slv.yaml\n  So nothing was removed.\n"
    );
    assert_eq!(lab.read("v.slv.yaml"), before);
    assert_eq!(lab.ok(&vault(&["get", "-n", "A", "--quiet"])), "3\n");

    // Nobody is there who could answer, but a script can do it.
    let put = vault(&["put", "-n", "A", "--value", "5"]);
    assert!(lab.run_with_input(&put, b"yes\n").status.success());
    assert_eq!(lab.run_with_input(&put, b"no\n").status.code(), Some(1));
    assert_eq!(lab.ok(&vault(&["get", "-n", "A"])), "5\n");
}

#[test]
fn an_empty_list_is_no_problem() {
    let lab = Lab::new("empty-lists");
    for (args, message) in [
        (
            &["vault", "list"][..],
            "There are no vaults in this folder. With -r, SLV also looks below.\n",
        ),
        (
            &["vault", "list", "-r", "-d", "."],
            "There are no vaults in . and below.\n",
        ),
        (
            &["profile", "list"],
            "There are no profiles yet. Add one with `slv profile new`.\n",
        ),
    ] {
        assert_eq!(lab.done(args), message);
        assert_eq!(lab.ok(&[args, &["--format", "json"]].concat()), "[]\n");
    }
    let (url, _) = serve(answer_with("environments: {}\n"));
    lab.done(&["profile", "new", "http", "--name", "team", "--url", &url]);
    let message = lab.done(&["env", "ls"]);
    assert_eq!(message, "The profile team has no environments yet.\n");
    assert_eq!(lab.ok(&["env", "ls", "--format", "json"]), "[]\n");

    // But whoever wants to give access to somebody has to know that there is nobody.
    let message = lab.ends_with(3, &["vault", "new", "-v", "v.slv.yaml", "-s", "bob"]);
    assert!(
        message.starts_with("error: no environment of the profile team fits \"bob\"\n"),
        "{message}"
    );
    assert!(!lab.path("v.slv.yaml").exists());
}

/// Scripts can tell the problems apart without reading the message.
#[test]
fn every_kind_of_problem_has_an_exit_code() {
    let lab = lab_with_vault("codes", &[("A", b"1")]);
    lab.write("values.yaml", "a: b\n");
    let key = lab.public_key.clone();
    let exists = ["vault", "new", "-v", "v.slv.yaml", "-k", &key];
    for (code, args, message) in [
        (
            2,
            &["vault", "get"][..],
            "error: this command needs a vault\n  Name it with -v, such as -v shop.slv.yaml.\n",
        ),
        (
            2,
            &["vault", "new", "-v", "x"],
            "error: this command needs an environment\n",
        ),
        (
            2,
            &["vault", "new", "-v", "x", "-k", "SLV_ESK_X"],
            "error: --env-pubkey: this is not a public key of SLV\n",
        ),
        (
            2,
            &["env", "new", "service", "direct"],
            "error: the new environment needs a name\n",
        ),
        (
            2,
            &["env", "show"],
            "error: this command needs an environment\n",
        ),
        (2, &["vault", "access"], "Change who can read a vault\n"),
        // The other names of these commands would only confuse here.
        (
            2,
            &["vault", "access", "-v", "v.slv.yaml"],
            "error: 'slv vault access' requires a subcommand but one was not provided\n  \
             [subcommands: grant, rm]\n",
        ),
        (2, &["nope"], "error: unrecognized subcommand 'nope'\n"),
        (
            2,
            &["vault", "--format", "json", "get", "-v", "v.slv.yaml"],
            "error: --format belongs behind the command\n",
        ),
        (
            3,
            &["vault", "-v", "v"],
            "error: there is no vault v\n  Did you mean v.slv.yaml?\n",
        ),
        (
            3,
            &["vault", "put", "-v", "v.slv.yaml", "--file", "nope.env"],
            "error: there is no file nope.env\n",
        ),
        (
            3,
            &["vault", "ref", "-v", "v.slv.yaml", "--file", "nope.yaml"],
            "error: there is no file nope.yaml\n",
        ),
        (
            3,
            &["vault", "list", "-d", "nope"],
            "error: there is no folder nope\n",
        ),
        (
            3,
            &["vault", "new", "-v", "x", "-k", &key, "--env-self"],
            "error: this computer has no environment of its own\n",
        ),
        (
            3,
            &["env", "show", "self"],
            "error: this computer has no environment of its own\n",
        ),
        (3, &["env", "ls"], "error: there is no active profile\n"),
        (1, &exists, "error: v.slv.yaml exists already\n"),
        (1, &["tui"], "error: `slv tui` needs a terminal\n"),
        (1, &["web"], "error: `slv web` needs a terminal, "),
        (
            1,
            &["vault", "-v", "values.yaml"],
            "error: values.yaml is not a vault\n",
        ),
    ] {
        let found = lab.ends_with(code, args);
        assert!(found.starts_with(message), "{args:?}: {found}");
    }
    assert!(!lab.path("x.slv.yaml").exists());

    let get = ["vault", "get", "-v", "v.slv.yaml", "-n", "A"];
    for (key, problem) in [
        (
            "",
            "error: SLV has no key on this computer\n  Create one with",
        ),
        (
            "SLV_ESB_ABC",
            "error: SLV_ENV_SECRET_KEY has something else in it than a secret key\n",
        ),
    ] {
        let mut command = lab.command(&get);
        let output = command.env("SLV_ENV_SECRET_KEY", key).output().unwrap();
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.starts_with(problem), "{message}");
    }
}

#[test]
fn everything_that_scripts_look_at_can_be_data() {
    let lab = lab_with_vault("data", &[("A", b"1")]);
    let json = |args: &[&str]| -> serde_json::Value {
        let mut command = lab.command(&[args, &["--format", "json"]].concat());
        // Whoever only looks at something needs no key.
        let output = command.env_remove("SLV_ENV_SECRET_KEY").output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(output.stderr, b"", "{args:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let args = [
        "env",
        "new",
        "service",
        "direct",
        "-n",
        "ci",
        "-e",
        "team@example.com",
        "-t",
        "a,b",
        "--ecc",
        "--quiet",
    ];
    let mut ci = json(&args);
    let secret_key = ci["secretKey"].take();
    assert!(secret_key.as_str().unwrap().starts_with("SLV_ESK_"));
    let definition = ci["definition"].as_str().unwrap().to_string();
    let key = ci["publicKey"].as_str().unwrap().to_string();
    let mut expected = serde_json::json!({
        "name": "ci",
        "email": "team@example.com",
        "type": "service",
        "tags": ["a", "b"],
        "publicKey": key,
        "definition": definition,
        "secretKey": null,
    });
    assert_eq!(ci, expected);
    expected.as_object_mut().unwrap().remove("secretKey");
    assert_eq!(json(&["env", "show", "-e", &definition]), expected);

    let entry = format!("{{publicKey: {key}, name: ci, type: service}}");
    let manifest = format!("root: {entry}\nenvironments:\n  {key}: {entry}\n");
    let (url, _) = serve(move |_| (200, String::new(), manifest.clone()));
    lab.done(&["profile", "new", "http", "--name", "team", "--url", &url]);
    let ci = serde_json::json!({
        "name": "ci", "email": "", "type": "service", "tags": [], "publicKey": key,
    });
    assert_eq!(json(&["env", "ls"]), serde_json::json!([ci]));
    let mut profiles = json(&["profile", "list"]);
    assert!(profiles[0]["syncedAt"].take().is_string());
    let expected = serde_json::json!([{
        "name": "team", "isActive": true, "type": "http", "address": url, "isReadOnly": true,
        "syncedAt": null,
    }]);
    assert_eq!(profiles, expected);

    lab.done(&["vault", "access", "grant", "-v", "v.slv.yaml", "-s", "ci"]);
    let plain = ["-n", "REGION", "--value", "eu-west-1", "--plaintext"];
    lab.done(&[&["vault", "put", "-v", "v.slv.yaml"], &plain[..]].concat());
    let vault = json(&["vault", "-v", "v.slv.yaml"]);
    let time = vault["secrets"][0]["encryptedAt"].clone();
    assert!(time.is_string());
    let expected = serde_json::json!({
        "file": "v.slv.yaml",
        "name": "v",
        "publicKey": vault["publicKey"],
        "secrets": [
            {"name": "A", "isPlaintext": false, "encryptedAt": time},
            {"name": "REGION", "isPlaintext": true},
        ],
        "readers": [
            {"publicKey": lab.public_key, "isSelf": false, "isRoot": false},
            {"publicKey": key, "name": "ci", "type": "service", "isSelf": false, "isRoot": true},
        ],
    });
    assert_eq!(vault, expected);

    // One that is broken is no reason to leave out the others.
    fs::create_dir(lab.path("sub")).unwrap();
    lab.write("sub/broken.slv.yaml", "a: b\n");
    let vaults = json(&["vault", "list", "-r"]);
    assert_eq!(vaults[1]["file"], "v.slv.yaml");
    assert_eq!(vaults[1]["secrets"], vault["secrets"]);
    let file = Path::new("sub").join("broken.slv.yaml");
    assert_eq!(vaults[0]["file"], file.to_str().unwrap());
    assert_eq!(vaults[0]["error"], "the vault has no public key");
    let version = json(&["version"]);
    assert!(version["version"].as_str().unwrap().starts_with('v'));
    let yaml = lab.ok(&["vault", "-v", "v.slv.yaml", "--format", "YAML"]);
    assert!(yaml.starts_with("file: v.slv.yaml\nname: v\n"), "{yaml}");
}

#[test]
fn a_vault_is_shown_with_its_values_and_readers() {
    let lab = lab_with_vault("tables", &[("A", b"one\n")]);
    let plain = ["put", "-n", "REGION", "--value", "eu", "--plaintext"];
    lab.done(&[&["vault", "-v", "v.slv.yaml"], &plain[..]].concat());
    let show = |key: &str| {
        let mut command = lab.command(&["vault", "-v", "v.slv.yaml"]);
        let output = command.env("SLV_ENV_SECRET_KEY", key).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        [output.stdout, output.stderr].map(|text| String::from_utf8(text).unwrap())
    };
    let [text, message] = show(&lab.secret_key);
    assert_eq!(message, "");
    let parts: Vec<&str> = text.split("\n\n").collect();
    assert_eq!(parts[0], "v.slv.yaml    2 values, 1 reader");
    let values = cells(parts[1]);
    assert_eq!(values[0], ["NAME", "VALUE", "TYPE", "ENCRYPTED"]);
    assert_eq!(values[1][..3], ["A", "one", "secret"]);
    assert_eq!(values[2], ["REGION", "eu", "plain", ""]);
    // Nobody knows the only reader, but a script gets its whole key.
    let readers = parts[2].lines().nth(1).unwrap();
    assert_eq!(readers, format!("(unknown)   {}", lab.public_key));

    // Without a key, what isn't encrypted is still there.
    let [text, message] = show("");
    let values = cells(text.split("\n\n").nth(1).unwrap());
    assert_eq!(values[1][..3], ["A", "(locked)", "secret"]);
    assert_eq!(values[2][..3], ["REGION", "eu", "plain"]);
    assert_eq!(
        message,
        "The values stay locked: SLV has no key on this computer.\n"
    );
    let list = cells(&lab.ok(&["vault", "ls", "--details", "-d", "."]));
    assert_eq!(list[0], ["FILE", "NAME", "VALUES", "READERS"]);
    assert_eq!(
        list[1][0],
        if cfg!(windows) {
            ".\\v.slv.yaml"
        } else {
            "./v.slv.yaml"
        }
    );
}

/// Like `slv vault get ... | head -1`.
#[cfg(unix)]
#[test]
fn a_reader_that_stops_early_is_no_problem() {
    let lab = lab_with_vault("closed-pipe", &[("BIG", &[b'x'; 300_000])]);
    let mut command = lab.command(&["vault", "get", "-v", "v.slv.yaml", "--format", "json"]);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdout
        .take()
        .unwrap()
        .read_exact(&mut [0; 10])
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(141));
    assert_eq!(output.stderr, b"");
}

// ------------------------------------------------- environments and access

#[test]
fn a_new_key_is_shown_even_if_the_profile_can_not_be_changed() {
    let lab = Lab::new("add-fails");
    let (url, _) = serve(answer_with("environments: {}\n"));
    lab.ok(&["profile", "new", "http", "--name", "web", "--url", &url]);
    let args = ["env", "new", "service", "direct", "--name", "x", "--add"];
    // That is known before there is a key.
    let output = lab.run(&args);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.starts_with("error: the profile web can only be read\n"),
        "{message}"
    );

    // This one only fails when it is used.
    let folder = lab.dir.join("app/profiles/team");
    fs::create_dir_all(folder.join("data")).unwrap();
    let profile = "type: git\nreadOnly: false\nsyncedAt: \"2999-01-01T00:00:00Z\"\n\
                   syncInterval: 1h0m0s\nconfig:\n    repo: https://127.0.0.1:1/x.git\n";
    fs::write(folder.join(".profile.yaml"), profile).unwrap();
    lab.ok(&["profile", "activate", "--name", "team"]);
    let output = lab.run(&args);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("\nSecret Key:      SLV_ESK_")
    );
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.contains("\nerror: the environment was not added to the profile team: "),
        "{message}"
    );
}

#[test]
fn access_is_only_taken_from_those_who_have_it() {
    let lab = Lab::new("access");
    let (bob, bob_key) = lab.new_env("bob");
    let (stranger, _) = lab.new_env("stranger");
    let created = lab.done(&[
        "vault",
        "new",
        "-v",
        "shop",
        "-k",
        &lab.public_key,
        "-k",
        &bob,
    ]);
    let [own, bob_in_short, stranger_in_short] =
        [&lab.public_key, &bob, &stranger].map(|key| short_key(key));
    assert_eq!(
        created,
        format!("Created shop.slv.yaml for {own} and {bob_in_short}\n")
    );
    let access = |code: i32, action: &str, key: &str| {
        let args = ["vault", "access", action, "-v", "shop.slv.yaml", "-k", key];
        lab.ends_with(code, &args)
    };
    // Without a change, the file stays as it is, or there would be something to commit.
    let old_version = lab.read("shop.slv.yaml").replace("v777.77.77", "v0.1.0");
    lab.write("shop.slv.yaml", &old_version);
    assert_eq!(
        access(0, "grant", &bob),
        format!("{bob_in_short} can already read shop.slv.yaml.\n")
    );
    let before = lab.read("shop.slv.yaml");
    assert_eq!(before, old_version);
    assert_eq!(
        access(0, "rm", &stranger),
        format!("{stranger_in_short} had no access to shop.slv.yaml.\n")
    );
    assert_eq!(lab.read("shop.slv.yaml"), before);
    assert_eq!(
        access(0, "grant", &stranger),
        format!("{stranger_in_short} can read shop.slv.yaml now\n")
    );
    access(0, "rm", &stranger);
    let message = access(0, "rm", &bob);
    let expected = format!("{bob_in_short} can't read shop.slv.yaml any more\n");
    assert!(message.starts_with(&expected), "{message}");
    let mut command = lab.command(&["vault", "get", "-v", "shop.slv.yaml"]);
    let output = command.env("SLV_ENV_SECRET_KEY", bob_key).output().unwrap();
    assert_eq!(output.status.code(), Some(4));
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.starts_with("error: this environment can't read the vault\n  Ask one of"),
        "{message}"
    );

    let before = lab.read("shop.slv.yaml");
    let message = access(1, "rm", &lab.public_key);
    assert!(
        message.starts_with("error: nobody could open the vault any more"),
        "{message}"
    );
    assert_eq!(lab.read("shop.slv.yaml"), before);
}

/// A name finds everybody whose name, email or tags have it inside, and a key can be longer than the
/// window. So there are only keys of those that no name finds alone.
#[test]
fn tab_suggests_who_can_be_picked() {
    let lab = Lab::new("tab");
    // In the order of the alphabet, because the keys are different each time.
    let suggest = |words: &[&str], option: &str, typed: &str| -> Vec<String> {
        let answer = lab.ok(&[&["__complete"], words, &[option, typed]].concat());
        let lines = answer.strip_suffix(":4\n").unwrap().lines();
        let mut lines: Vec<_> = lines.map(str::to_string).collect();
        lines.sort();
        lines
    };
    let lines = |lines: &[String]| {
        let mut lines = lines.to_vec();
        lines.sort();
        lines
    };
    let stranger = lab.new_env("stranger").0;
    let readers = [&lab.public_key, &stranger].map(|key| format!("{key}\t{}", short_key(key)));
    let both = format!("{},{stranger}", lab.public_key);
    lab.done(&["vault", "new", "-v", "ours", "-k", &both]);
    let words = ["vault", "access", "rm", "-v", "ours.slv.yaml"];
    assert_eq!(suggest(&words, "-k", ""), lines(&readers));
    assert_eq!(suggest(&words, "-s", ""), [""; 0]);

    let new_key = |name: &str| lab.new_env(name).0;
    let [root, ci, ci_prod, ci_eu, dana, nobody, former] =
        ["root", "ci", "ci-prod", "ci,eu", "dana", "nobody", "former"].map(new_key);
    let env = |key: &str, name: &str, email: &str| {
        format!("{{publicKey: {key}, name: '{name}', email: '{email}', type: service}}\n")
    };
    let envs = [
        format!("root: {}environments:\n", env(&root, "recovery", "")),
        format!("  {ci}: {}", env(&ci, "ci", "")),
        format!("  {ci_prod}: {}", env(&ci_prod, "ci-prod", "")),
        format!("  {ci_eu}: {}", env(&ci_eu, "ci,eu", "")),
        format!("  {dana}: {}", env(&dana, "Dana", "dana@example.com")),
        format!("  {nobody}: {}", env(&nobody, "", "nobody@example.com")),
    ]
    .concat();
    let folder = lab.dir.join("app/profiles/team");
    let data = folder.join("data");
    fs::create_dir_all(&data).unwrap();
    let profile = "type: git\nreadOnly: true\nsyncedAt: \"2999-01-01T00:00:00Z\"\n\
                   syncInterval: 1h0m0s\nconfig:\n    repo: https://127.0.0.1:1/x.git\n";
    fs::write(folder.join(".profile.yaml"), profile).unwrap();
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=x", "-c", "user.email=x@example.com"];
        lab.git(&[&["-C", data.to_str().unwrap()], &who[..], args].concat());
    };
    git(&["init", "--quiet"]);
    let with_former = format!("{envs}  {former}: {}", env(&former, "Fay", ""));
    for envs in [with_former, envs] {
        fs::write(data.join("environments.yaml"), envs).unwrap();
        git(&["add", "--all"]);
        git(&["commit", "--quiet", "--message", "x"]);
    }
    lab.ok(&["profile", "activate", "--name", "team"]);
    // The root environment can read it as well.
    let readers = [&lab.public_key, &ci, &dana, &nobody, &former, &stranger];
    let readers = readers.map(String::as_str);
    lab.done(&["vault", "new", "-v", "shop", "-k", &readers.join(",")]);

    // Only who can read the vault can lose that. The root environment should not, so it isn't there.
    let rm = ["vault", "access", "rm", "-v", "shop.slv.yaml"];
    let [dana_by_name, ci_by_name] = ["Dana\tdana@example.com", "ci\tservice"];
    assert_eq!(suggest(&rm, "-s", ""), [dana_by_name, ci_by_name]);
    let nameless = format!("{nobody}\t{}, nobody@example.com", short_key(&nobody));
    let not_there = |key: &str| format!("{key}\t{}, not in the profile", short_key(key));
    let expected = lines(&[
        nameless.clone(),
        format!("{former}\tFay, no longer in the profile"),
        not_there(&lab.public_key),
        not_there(&stranger),
    ]);
    assert_eq!(suggest(&rm, "-k", ""), expected);

    // A search for `ci` also finds the others, and `ci,eu` are two searches. It takes a key to pick only
    // one of them.
    let expected = lines(&[
        nameless,
        format!("{ci}\tci, service"),
        format!("{ci_eu}\tci,eu, service"),
    ]);
    for words in [
        &["env", "rm"][..],
        &["vault", "new", "-v", "new"],
        &["vault", "access", "grant", "-v", "shop.slv.yaml"],
    ] {
        assert_eq!(suggest(words, "-k", ""), expected, "{words:?}");
        let others = ["ci,eu\tservice", "ci-prod\tservice"];
        let by_name = [dana_by_name, ci_by_name, others[0], others[1]];
        assert_eq!(suggest(words, "-s", ""), by_name, "{words:?}");
    }

    lab.done(&[&rm[..], &["-k", &stranger]].concat());
    assert_eq!(suggest(&rm, "-k", &stranger[..50]), [""; 0]);
}

#[test]
fn credentials_are_not_sent_without_encryption() {
    let lab = Lab::new("exposed");
    // Nobody can ever have this name, so nothing would answer.
    let http = [
        "profile",
        "new",
        "http",
        "--name",
        "x",
        "--url",
        "http://slv.invalid",
    ];
    let git = [
        "profile",
        "new",
        "git",
        "--name",
        "x",
        "--repo",
        "http://slv.invalid/x.git",
    ];
    let header = ["--auth-header", "Authorization: Bearer top-secret"];
    let login = ["--username", "me", "--token", "top-secret"];
    for args in [[&http[..], &header].concat(), [&git[..], &login].concat()] {
        let message = lab.fails(&args);
        assert!(
            message.contains("no encryption") && message.contains("--allow-http"),
            "{message}"
        );
        assert!(!message.contains("top-secret"), "{message}");
    }
    for args in [&http[..], &[&http[..], &header, &["--allow-http"]].concat()] {
        let message = lab.fails(args);
        assert!(message.starts_with("warning: the profile x comes from http://slv.invalid"));
        assert!(!message.contains("--allow-http"), "{message}");
    }
    let wrong = ["--auth-header", "top-secret"];
    let args = [
        "profile",
        "new",
        "http",
        "--name",
        "x",
        "--url",
        "https://slv.invalid",
    ];
    let message = lab.fails(&[&args[..], &wrong].concat());
    assert!(
        message.contains("invalid header") && !message.contains("top-secret"),
        "{message}"
    );
}

// ----------------------------------------------------------------- the rest

#[cfg(unix)]
#[test]
fn a_command_gets_the_values_and_none_of_the_keys() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::ExitStatusExt;
    let items: &[(&str, &[u8])] = &[("A", b"1"), ("BINARY", b"\xff\xfe"), ("tls.crt", b"x\ny")];
    let lab = lab_with_vault("run", items);
    let mut command = lab.command(&[
        "vault",
        "run",
        "-v",
        "v.slv.yaml",
        "--prefix",
        "P_",
        "--",
        "env",
    ]);
    let not_text = OsStr::from_bytes(b"\xff\xfe");
    command
        .env("WEIRD", not_text)
        .env("SLV_ENV_SECRET_PASSWORD", "x");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let has = |line: &[u8]| {
        output
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|found| found == line)
    };
    assert!(
        has(b"P_A=1") && has(b"P_BINARY=\xff\xfe") && has(b"P_tls.crt=x") && has(b"WEIRD=\xff\xfe")
    );
    assert!(
        !output
            .stdout
            .windows(15)
            .any(|part| part == b"SLV_ENV_SECRET_")
    );

    let end_of = |script: &str| {
        lab.run(&["vault", "run", "-v", "v.slv.yaml", "--", "sh", "-c", script])
            .status
    };
    assert_eq!(end_of("exit 7").code(), Some(7));
    // A shell makes 137 of this.
    assert_eq!(end_of("kill -9 $$").signal(), Some(9));
    // SLV says nothing about itself, and a shell uses the same codes if a program doesn't start.
    lab.write("no-program", "");
    for (code, program, problem) in [
        (
            127,
            "no-such-program",
            "error: there is no program no-such-program\n",
        ),
        (
            126,
            "./no-program",
            "error: ./no-program can't be started: ",
        ),
        (0, "true", ""),
        (1, "false", ""),
    ] {
        let message = lab.ends_with(code, &["vault", "run", "-v", "v.slv.yaml", "--", program]);
        assert!(message.starts_with(problem), "{message}");
        assert_eq!(message.is_empty(), problem.is_empty(), "{message}");
    }
    lab.ends_with(125, &["vault", "run", "-v", "nope.slv.yaml", "--", "true"]);

    let put = [
        "vault",
        "put",
        "-v",
        "v.slv.yaml",
        "-n",
        "ZERO",
        "--value",
        "-",
    ];
    lab.run_with_input(&put, b"a\0b");
    let message = lab.ends_with(125, &["vault", "run", "-v", "v.slv.yaml", "--", "env"]);
    assert!(
        message.contains("the value of ZERO has a zero byte"),
        "{message}"
    );
}

/// Whoever stops a container only tells its first process, and that has to be the program: it may have
/// something to finish.
#[cfg(unix)]
#[test]
fn a_signal_reaches_the_command_itself() {
    let lab = lab_with_vault("signal", &[("A", b"1")]);
    let script = "trap 'echo finished $A; exit 3' TERM; echo $$; while :; do sleep 0.1; done";
    let args = ["vault", "run", "-v", "v.slv.yaml", "--", "sh", "-c", script];
    let mut command = lab.command(&args);
    let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), child.id().to_string());
    let sent = Command::new("kill").arg(line.trim()).status().unwrap();
    assert!(sent.success());
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "finished 1\n");
    assert_eq!(child.wait().unwrap().code(), Some(3));
}

/// The public key in the vault is enough for everything that only goes in.
#[test]
fn nobody_needs_access_to_put_something_into_a_vault() {
    let lab = lab_with_vault("no-access", &[("OLD", b"1")]);
    let (_, key_of_a_stranger) = lab.new_env("stranger");
    for key in [None, Some(key_of_a_stranger)] {
        let ok = |args: &[&str]| {
            let mut command = lab.command(&[&["vault", "-v", "v.slv.yaml"], args].concat());
            match &key {
                Some(key) => command.env("SLV_ENV_SECRET_KEY", key),
                None => command.env_remove("SLV_ENV_SECRET_KEY"),
            };
            let output = command.output().unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stderr).unwrap()
        };
        ok(&["put", "-n", "NEW", "--value", "2"]);
        ok(&["rm", "-n", "NEW"]);

        lab.write("c.yaml", "a: one # why\nb: '{{SLV.v.OLD}}'\n");
        let message = ok(&["ref", "--file", "c.yaml", "--force"]);
        assert_eq!(message, "Moved 1 value from c.yaml into v.slv.yaml\n");
        let expected = "a: '{{SLV.v.a}}' # why\nb: '{{SLV.v.OLD}}'\n";
        assert_eq!(lab.read("c.yaml"), expected);
        lab.ok(&["vault", "deref", "-v", "v.slv.yaml", "--file", "c.yaml"]);
        assert_eq!(lab.read("c.yaml"), "a: 'one' # why\nb: '1'\n");

        // SLV has just read the value itself, so it can tell what would become of it.
        lab.write("c.json", r#"{"path": "C:\\new"}"#);
        let warning = ok(&["ref", "--file", "c.json", "--force"]);
        assert!(warning.contains("would change: path"), "{warning}");
    }
}

#[test]
fn a_vault_opens_without_any_place_for_files_of_slv() {
    let lab = lab_with_vault("no-home", &[("A", b"1")]);
    let mut command = lab.command(&["vault", "get", "-v", "v.slv.yaml", "-n", "A"]);
    for name in ["HOME", "SLV_APP_DATA_DIR", "XDG_CONFIG_HOME", "AppData"] {
        command.env_remove(name);
    }
    let output = command.output().unwrap();
    assert_eq!(output.stdout, b"1\n", "{output:?}");
    let mut command = lab.command(&["profile", "list"]);
    let output = command
        .env_remove("HOME")
        .env_remove("SLV_APP_DATA_DIR")
        .output()
        .unwrap();
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.starts_with("error: SLV has no folder for its files"),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_files_of_slv() {
    use std::os::unix::fs::MetadataExt;
    let lab = Lab::new("permissions");
    let (url, _) = serve(answer_with("environments: {}\n"));
    lab.ok(&["profile", "new", "http", "--name", "team", "--url", &url]);
    let mode = |path: &str| fs::metadata(lab.dir.join(path)).unwrap().mode() & 0o777;
    for folder in ["app", "app/profiles"] {
        assert_eq!(mode(folder), 0o700, "{folder}");
    }
    for file in [
        "app/profiles/.profiles.yaml",
        "app/profiles/team/.profile.yaml",
    ] {
        assert_eq!(mode(file), 0o600, "{file}");
    }
    // A folder that was there before may be shared on purpose.
    fs::set_permissions(
        lab.dir.join("app"),
        std::os::unix::fs::PermissionsExt::from_mode(0o750),
    )
    .unwrap();
    lab.ok(&["profile", "list"]);
    assert_eq!(mode("app"), 0o750);
}

// ----------------------------------------------------------------- history

/// A vault in a Git repository, with the IDs of its two commits: Alice has made it, and then
/// somebody with a name for terminals has given Bob access, changed one secret and removed another.
fn lab_with_history(name: &str) -> (Lab, [String; 2], [String; 2]) {
    let lab = lab_with_vault(name, &[("A", b"one"), ("GONE", b"gone"), ("SAME", b"same")]);
    lab.git(&["init", "--quiet"]);
    let first = lab.commit("Alice", 1, "Add the vault\n\nIt has three secrets.");
    let (bob, bob_key) = lab.new_env("bob");
    let vault = |args: &[&str]| lab.ok(&[&["vault", "-v", "v.slv.yaml"], args].concat());
    vault(&["access", "grant", "-k", &bob]);
    vault(&["put", "-n", "A", "--value", "two", "--force"]);
    vault(&["rm", "-n", "GONE"]);
    let second = lab.commit("Eve\u{1b}[2J", 2, "Rotate A \u{1b}[31m");
    (lab, [first, second], [bob, bob_key])
}

#[test]
fn a_vault_in_a_git_repository_has_a_history() {
    let (lab, [first, second], [bob, _]) = lab_with_history("history");
    lab.ok(&[
        "vault",
        "put",
        "-v",
        "v.slv.yaml",
        "-n",
        "PLAIN",
        "--value",
        "x",
        "--plaintext",
    ]);
    // It takes no key to see who has done what.
    let history = |args: &[&str]| {
        let mut command = lab.command(&[&["vault", "-v", "v.slv.yaml"], args].concat());
        command.env_remove("SLV_ENV_SECRET_KEY").env("TZ", "UTC");
        let output = command.output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let table = history(&["history"]);
    assert_eq!(history(&["log"]), table);
    let rows = cells(&table);
    let time = match cfg!(windows) {
        true => &rows[2][0],
        false => "01 Jan 2026, 12:02",
    };
    let access = [&lab.public_key, &bob].map(|key| format!("Access for: {}", short_key(key)));
    let expected = [
        ["WHEN", "WHO", "WHAT", "COMMIT", "MESSAGE"],
        ["not committed yet", "", "Added: PLAIN", "", ""],
        [
            time,
            "Eve\\u{1b}[2J",
            &access[1],
            &second[..7],
            "Rotate A \\u{1b}[31m",
        ],
        ["", "", "Changed: A", "", ""],
        ["", "", "Removed: GONE", "", ""],
        [
            &rows[5][0],
            "Alice",
            "Created",
            &first[..7],
            "Add the vault",
        ],
        ["", "", &access[0], "", ""],
        ["", "", "Added: A, GONE, SAME", "", ""],
    ];
    assert_eq!(rows, expected, "{table}");
    let of_one = history(&["history", "-n", "GONE"]);
    assert!(
        of_one.contains("Removed: GONE") && of_one.contains("Added: GONE"),
        "{of_one}"
    );
    assert!(!of_one.contains("Changed") && !of_one.contains("Created"));

    let json = history(&["history", "--format", "json"]);
    let entries: serde_json::Value = serde_json::from_str(&json).unwrap();
    let not_committed = serde_json::json!({"changes": [
        {"type": "secretAdded", "name": "PLAIN", "value": "x", "isPlaintext": true, "isCurrent": true},
    ]});
    assert_eq!(entries[0], not_committed);
    let mut entry = entries[1].clone();
    let date = entry["date"].take();
    assert!(cfg!(windows) || date == "2026-01-01T12:02:00Z", "{date}");
    let expected = serde_json::json!({
        "commit": second,
        "author": "Eve\u{1b}[2J",
        "email": "who@example.com",
        "date": null,
        "message": "Rotate A \u{1b}[31m",
        "changes": [
            {"type": "accessAdded", "publicKey": bob},
            {"type": "secretChanged", "name": "A", "valueIn": second, "isCurrent": true},
            {"type": "secretRemoved", "name": "GONE", "valueIn": first},
        ],
    });
    assert_eq!(entry, expected);
    assert_eq!(
        entries[2]["message"],
        "Add the vault\n\nIt has three secrets."
    );
    assert_eq!(entries.as_array().unwrap().len(), 3);
    let yaml = history(&["history", "--format", "yaml", "-n", "SAME"]);
    assert!(yaml.contains("type: secretAdded"), "{yaml}");

    let message = lab.ends_with(3, &["vault", "history", "-v", "v.slv.yaml", "-n", "NOPE"]);
    assert_eq!(
        message,
        "error: there is no secret NOPE in the history of v.slv.yaml\n"
    );
    let message = lab.ends_with(3, &["vault", "history", "-v", "nope.slv.yaml"]);
    assert!(
        message.starts_with("error: there is no vault nope.slv.yaml\n"),
        "{message}"
    );
    let url = "https://example.com/v.slv.yaml";
    let message = lab.fails(&["vault", "history", "-v", url]);
    assert!(message.contains("in no Git repository"), "{message}");
}

#[test]
fn old_values_are_still_there() {
    let (lab, [first, second], [bob, bob_key]) = lab_with_history("old-values");
    let run = |args: &[&str], key: Option<&str>| {
        let mut command = lab.command(&[&["vault", "-v", "v.slv.yaml"], args].concat());
        match key {
            Some(key) => command.env("SLV_ENV_SECRET_KEY", key),
            None => command.env_remove("SLV_ENV_SECRET_KEY"),
        };
        let output = command.output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (
            output.status.success(),
            text(output.stdout),
            text(output.stderr),
        )
    };
    let get = |name: &str, commit: &str, key| {
        let (_, value, message) = run(&["get", "-n", name, "--commit", commit], key);
        value + &message
    };
    let own_key = Some(lab.secret_key.as_str());
    assert_eq!(get("A", &first, own_key), "one\n");
    assert_eq!(get("A", "HEAD", own_key), "two\n");
    assert_eq!(get("GONE", "HEAD~1", own_key), "gone\n");
    // Bob got access only later. But the vault still has the same key.
    assert_eq!(get("A", &first[..8], Some(&bob_key)), "one\n");
    let short = &second[..8];
    assert_eq!(
        get("GONE", short, own_key),
        format!(
            "error: there is no secret GONE in the vault of {short}\n  \
             That commit has removed it. The value is in the one before: {short}~1\n"
        )
    );
    assert_eq!(
        get("A", "nope", own_key),
        "error: there is no commit nope in this repository\n"
    );
    let args = ["vault", "get", "-v", "nope.slv.yaml", "--commit", "HEAD"];
    let message = lab.ends_with(3, &args);
    assert!(
        message.starts_with("error: there is no vault nope.slv.yaml\n"),
        "{message}"
    );
    let (_, json, _) = run(&["get", "--commit", &first, "--format", "json"], own_key);
    let values: serde_json::Value = serde_json::from_str(&json).unwrap();
    let expected = serde_json::json!({"A": "one", "GONE": "gone", "SAME": "same"});
    assert_eq!(values, expected);

    // As long as the vault has the same key, nobody needs one to bring something back.
    let restore = |args: &[&str], key| run(&[&["restore"], args].concat(), key);
    let args = ["-n", "GONE", "-n", "SAME", "--commit", &first];
    let (is_ok, text, message) = restore(&args, None);
    assert!(is_ok && text.is_empty(), "{text}{message}");
    assert_eq!(
        message,
        format!("Restored GONE in v.slv.yaml from {first}\n")
    );
    let a_from_first = ["-n", "A", "--commit", &first];
    let (is_ok, _, message) = restore(&a_from_first, None);
    assert!(!is_ok && message.contains("Add --force"), "{message}");
    assert!(restore(&[&a_from_first[..], &["--force"]].concat(), None).0);
    let now = |key| run(&["get", "--format", "json"], key).1;
    assert_eq!(now(own_key), json);
    let (is_ok, _, message) = restore(&a_from_first, None);
    assert!(
        is_ok && message.starts_with("A in v.slv.yaml is already as it was at "),
        "{message}"
    );

    // Without Bob, there is a new key.
    lab.ok(&["vault", "access", "-v", "v.slv.yaml", "revoke", "-k", &bob]);
    lab.commit("Alice", 3, "Bob has left");
    let args = ["-n", "A", "--commit", &second, "--force"];
    let (is_ok, _, message) = restore(&args, None);
    assert!(!is_ok && message.contains("has no key"), "{message}");
    let (is_ok, _, message) = restore(&args, own_key);
    assert!(is_ok, "{message}");
    let warning = "\nwarning: whoever has lost access may still know what was restored: ";
    assert!(
        message.contains(&format!("{warning}{}", short_key(&bob))),
        "{message}"
    );
    assert_eq!(run(&["get", "-n", "A"], own_key).1, "two\n");
    assert!(!run(&["get", "-n", "A"], Some(&bob_key)).0);
    assert_eq!(get("A", &second, Some(&bob_key)), "two\n");
    let message = get("A", "HEAD", Some(&bob_key));
    assert_eq!(
        message,
        "error: this environment can't read the vault as it was at HEAD\n  \
         Ask somebody who could read it at that time.\n"
    );
}
