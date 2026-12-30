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

    /// Expects success and returns what was printed.
    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Expects exit code 1 and returns the message.
    #[track_caller]
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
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
        let message = lab.fails(&["profile", "rm", "--name", name]);
        assert_eq!(message, "profile not found\n", "{name}");
        let message = lab.fails(&["profile", "activate", "--name", name]);
        assert!(message.contains("not found"), "{name}: {message}");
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
        assert!(message.contains("exists already"), "{message}");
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
    assert!(message.contains("unexpected status code: 503"), "{message}");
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
        assert_eq!(message.matches("Warning:").count(), 1, "{message}");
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
        assert!(!message.contains("Warning:"), "{message}");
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
    assert!(message.contains("exists already"), "{message}");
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
    assert!(message.starts_with("Warning: v.slv.yaml contains the values of a Kubernetes secret"));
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
    assert!(text.contains("Tags:        [a b c]\n"), "{text}");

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
    let message = lab.ok(&["vault", "rm", "-v", "v.slv.yaml", "-n", "A,B"]);
    assert_eq!(
        message,
        "Successfully deleted secrets [A B] from vault v.slv.yaml\n"
    );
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
    assert!(lab.ok(&run).contains("\n-q false --force=true\n"));

    // In front of the command, they are for SLV, also without a space.
    for options in [
        &["-v=v.slv.yaml", "echo", "-v=x", "-cy"][..],
        &["-vv.slv.yaml", "echo", "-v=x", "-cy"],
        &["-v=v.slv.yaml", "-c=echo -v=x -cy"],
        &["-vv.slv.yaml", "-cecho -v=x -cy"],
        &["-v", "v.slv.yaml", "--", "echo", "-v=x", "-cy"],
    ] {
        let output = lab.ok(&[&["vault", "run"], options].concat());
        assert!(output.contains("\n-v=x -cy\n"), "{options:?}: {output}");
    }
    let message = lab.fails(&["vault", "run", "-v", "v.slv.yaml", "--quiet", "echo"]);
    assert!(
        message.contains("unexpected argument '--quiet'"),
        "{message}"
    );

    let help = lab.ok(&["vault", "put", "--help"]);
    assert!(
        help.contains("--force  ") && !help.contains("--force["),
        "{help}"
    );
    let message = lab.fails(&["vault", "put", "-v", "v.slv.yaml", "--force=maybe"]);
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
        warning.starts_with("Warning: --with-metadata only"),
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

    // An unknown format has always been ignored.
    let (value, warning) = get(&["-n", "TEXT", "--format", "bogus"]);
    assert_eq!(value, "p\u{e4}ss\n".as_bytes());
    assert!(
        warning.starts_with("Warning: there is no format \"bogus\""),
        "{warning}"
    );
    let message = lab.fails(&["vault", "get", "-v", "v.slv.yaml", "-n", "NOPE"]);
    assert_eq!(message, "item NOPE not found\n");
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
    assert!(
        lines[0].starts_with("\u{2502} PEM  \u{2502} one "),
        "{table}"
    );
    assert!(
        lines[1].starts_with("\u{2502}      \u{2502} two "),
        "{table}"
    );

    let name = "x\x1b[31m\nPublic Key: FAKE";
    let text = lab.ok(&["env", "new", "service", "direct", "--ecc", "--name", name]);
    assert!(
        text.contains("Name:        x\\u{1b}[31m\\nPublic Key: FAKE\n"),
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
    let message = lab.fails(&["vault", "get", "-v", "\x1b[2J.slv.yaml", "-n", "\x1b[2J"]);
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
    assert!(message.contains("profile (web) does not support adding"));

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
            .contains("Secret Key:\t SLV_ESK_")
    );
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.starts_with("the environment was not added to profile (team)"),
        "{message}"
    );
}

#[test]
fn access_is_only_taken_from_those_who_have_it() {
    let lab = Lab::new("access");
    let (bob, bob_key) = lab.new_env("bob");
    let (stranger, _) = lab.new_env("stranger");
    let created = lab.ok(&[
        "vault",
        "new",
        "-v",
        "shop",
        "-k",
        &lab.public_key,
        "-k",
        &bob,
    ]);
    assert_eq!(created, "Created vault: shop.slv.yaml\n");
    let access = |action: &str, key: &str| {
        lab.run(&["vault", "access", action, "-v", "shop.slv.yaml", "-k", key])
    };
    // Without a change, the file stays as it is, or there would be something to commit.
    let old_version = lab.read("shop.slv.yaml").replace("v777.77.77", "v0.1.0");
    lab.write("shop.slv.yaml", &old_version);
    assert!(access("grant", &bob).status.success());
    let before = lab.read("shop.slv.yaml");
    assert_eq!(before, old_version);
    let output = access("rm", &stranger);
    assert!(output.status.success());
    let message = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        message,
        "Nobody of them had access to the vault shop.slv.yaml\n"
    );
    assert_eq!(lab.read("shop.slv.yaml"), before);
    assert_eq!(
        access("rm", &bob).stdout,
        b"Revoked vault access: shop.slv.yaml\n"
    );
    let mut command = lab.command(&["vault", "get", "-v", "shop.slv.yaml"]);
    let output = command.env("SLV_ENV_SECRET_KEY", bob_key).output().unwrap();
    assert_eq!(
        output.stderr,
        b"vault is not accessible by the environment\n"
    );

    let before = lab.read("shop.slv.yaml");
    let output = access("rm", &lab.public_key);
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(
        message.starts_with("nobody could open the vault any more"),
        "{message}"
    );
    assert_eq!(lab.read("shop.slv.yaml"), before);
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
        assert!(message.starts_with("Warning: the profile x comes from http://slv.invalid"));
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

    let exit_code = |script: &str| {
        lab.run(&["vault", "run", "-v", "v.slv.yaml", "--", "sh", "-c", script])
            .status
            .code()
    };
    assert_eq!(exit_code("exit 7"), Some(7));
    assert_eq!(exit_code("kill -9 $$"), Some(137));
    let message = lab.fails(&["vault", "run", "-v", "v.slv.yaml", "--", "no-such-program"]);
    assert!(message.starts_with("no-such-program: "), "{message}");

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
    let message = lab.fails(&["vault", "run", "-v", "v.slv.yaml", "--", "env"]);
    assert!(
        message.contains("the value of ZERO has a zero byte"),
        "{message}"
    );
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
        assert_eq!(ok(&["ref", "--file", "c.yaml", "--force"]), "");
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
        message.starts_with("SLV has no folder for its files"),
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
    let rows: Vec<Vec<&str>> = table
        .lines()
        .filter(|line| line.starts_with('\u{2502}'))
        .map(|line| {
            let cells = line.trim_matches('\u{2502}').split('\u{2502}');
            cells.map(str::trim).collect()
        })
        .collect();
    let time = if cfg!(windows) {
        rows[2][0]
    } else {
        "01-Jan-2026 12:02:00"
    };
    let (key, his_key) = (&lab.public_key[..20], &bob[..20]);
    let access = [key, his_key].map(|key| format!("Access for: {key}..."));
    let expected = [
        ["WHEN", "WHO", "WHAT", "COMMIT", "MESSAGE"],
        ["Not committed yet", "", "Added: PLAIN", "", ""],
        [
            time,
            "Eve\\u{1b}[2J",
            &access[1],
            &second[..7],
            "Rotate A \\u{1b}[31m",
        ],
        ["", "", "Changed: A", "", ""],
        ["", "", "Removed: GONE", "", ""],
        [rows[5][0], "Alice", "Created", &first[..7], "Add the vault"],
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

    let message = lab.fails(&["vault", "history", "-v", "v.slv.yaml", "-n", "NOPE"]);
    assert_eq!(message, "item NOPE not found\n");
    let message = lab.fails(&["vault", "history", "-v", "nope.slv.yaml"]);
    assert_eq!(message, "vault not found\n");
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
        format!("item GONE not found at {short}, which has removed it. Use {short}~1\n")
    );
    assert_eq!(
        get("A", "nope", own_key),
        "there is no commit nope in this repository\n"
    );
    let (_, json, _) = run(&["get", "--commit", &first, "--format", "json"], own_key);
    let values: serde_json::Value = serde_json::from_str(&json).unwrap();
    let expected = serde_json::json!({"A": "one", "GONE": "gone", "SAME": "same"});
    assert_eq!(values, expected);

    // As long as the vault has the same key, nobody needs one to bring something back.
    let restore = |args: &[&str], key| run(&[&["restore"], args].concat(), key);
    let args = ["-n", "GONE", "-n", "SAME", "--commit", &first];
    let (is_ok, text, message) = restore(&args, None);
    assert!(is_ok && message.is_empty(), "{message}");
    assert!(text.contains("restored GONE from"), "{text}");
    let a_from_first = ["-n", "A", "--commit", &first];
    let (is_ok, _, message) = restore(&a_from_first, None);
    assert!(!is_ok && message.contains("Use --force"), "{message}");
    assert!(restore(&[&a_from_first[..], &["--force"]].concat(), None).0);
    let now = |key| run(&["get", "--format", "json"], key).1;
    assert_eq!(now(own_key), json);
    let (is_ok, text, _) = restore(&a_from_first, None);
    assert!(
        is_ok && text.contains("has the same value already"),
        "{text}"
    );

    // Without Bob, there is a new key.
    lab.ok(&["vault", "access", "-v", "v.slv.yaml", "revoke", "-k", &bob]);
    lab.commit("Alice", 3, "Bob has left");
    let args = ["-n", "A", "--commit", &second, "--force"];
    let (is_ok, _, message) = restore(&args, None);
    assert!(!is_ok && message.contains("not configured"), "{message}");
    let (is_ok, _, message) = restore(&args, own_key);
    assert!(is_ok, "{message}");
    let warning = "Warning: whoever has lost access may still know what was restored";
    assert!(message.starts_with(warning), "{message}");
    assert!(message.contains(&bob[..20]), "{message}");
    assert_eq!(run(&["get", "-n", "A"], own_key).1, "two\n");
    assert!(!run(&["get", "-n", "A"], Some(&bob_key)).0);
    assert_eq!(get("A", &second, Some(&bob_key)), "two\n");
    let message = get("A", "HEAD", Some(&bob_key));
    assert_eq!(
        message,
        "your environment can't read the vault as it was at HEAD\n"
    );
}
