use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-tmp")
        .join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn slv(dir: &Path, args: &[&str], secret_key: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_slv"));
    cmd.args(args)
        .current_dir(dir.join("work"))
        .env("HOME", dir.join("home"))
        .env("SLV_APP_DATA_DIR", dir.join("app"))
        .env("NO_COLOR", "1")
        .env("TERM", "dumb");
    if let Some(sk) = secret_key {
        cmd.env("SLV_ENV_SECRET_KEY", sk);
    } else {
        cmd.env_remove("SLV_ENV_SECRET_KEY");
        cmd.env_remove("SLV_ENV_SECRET_BINDING");
    }
    cmd.output().unwrap()
}

#[test]
fn cli_action_flow_works_with_emulated_environment() {
    let dir = temp_dir("cli-smoke");
    fs::create_dir_all(dir.join("home")).unwrap();
    fs::create_dir_all(dir.join("app")).unwrap();
    fs::create_dir_all(dir.join("work")).unwrap();

    let version = slv(&dir, &["--version"], None);
    assert!(version.status.success());
    let version_out = String::from_utf8_lossy(&version.stdout);
    assert!(version_out.contains("SLV Version  : v"));
    assert!(version_out.contains("Rust Version :"));

    let env_out = slv(
        &dir,
        &["env", "new", "service", "direct", "--name", "test-action"],
        None,
    );
    assert!(
        env_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&env_out.stderr)
    );
    let env_stdout = String::from_utf8_lossy(&env_out.stdout).into_owned();
    let public_key = env_stdout
        .lines()
        .find_map(|l| l.strip_prefix("Public Key:"))
        .map(str::trim)
        .unwrap()
        .to_string();
    let secret_key = env_stdout
        .lines()
        .find_map(|l| l.strip_prefix("Secret Key:"))
        .map(str::trim)
        .unwrap()
        .to_string();
    assert!(public_key.starts_with("SLV_EPK_"));
    assert!(secret_key.starts_with("SLV_ESK_"));

    let new_vault = slv(
        &dir,
        &[
            "vault",
            "new",
            "-v",
            "pets.slv.yml",
            "--env-pubkey",
            &public_key,
        ],
        None,
    );
    assert!(
        new_vault.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&new_vault.stderr)
    );
    let put = slv(
        &dir,
        &[
            "vault",
            "put",
            "-v",
            "pets.slv.yml",
            "--name",
            "AWESOME_CAT",
            "--value",
            "Kuwan",
        ],
        None,
    );
    assert!(
        put.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&put.stderr)
    );

    let export = slv(
        &dir,
        &[
            "vault",
            "export",
            "-v",
            "pets.slv.yml",
            "--format",
            "json",
            "--with-metadata",
        ],
        Some(&secret_key),
    );
    assert!(
        export.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&export.stderr)
    );
    let exported: serde_json::Value = serde_json::from_slice(&export.stdout).unwrap();
    assert_eq!(exported["AWESOME_CAT"]["value"], "Kuwan");

    let get = slv(
        &dir,
        &["vault", "get", "-v", "pets.slv.yml", "-n", "AWESOME_CAT"],
        Some(&secret_key),
    );
    assert!(
        get.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&get.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&get.stdout).trim(), "Kuwan");

    let list = slv(&dir, &["vault", "ls", "--details"], None);
    assert!(list.status.success());
    assert!(String::from_utf8_lossy(&list.stdout).contains("pets.slv.yml"));

    let completion = slv(&dir, &["completion", "bash"], None);
    assert!(completion.status.success());
    assert!(String::from_utf8_lossy(&completion.stdout).contains("_slv"));
    for (words, expected) in [
        (&["vault", "get", "--vault", ""][..], "pets.slv.yml\n:0\n"),
        (
            &["vault", "get", "--vault=pets.slv.yml", "--name", ""],
            "AWESOME_CAT\n:4\n",
        ),
        (&["vault", "get", "-v", "none.slv.yml", "-n", ""], ":4\n"),
    ] {
        let suggestions = slv(&dir, &[&["__complete"], words].concat(), None);
        assert!(suggestions.status.success());
        assert_eq!(String::from_utf8_lossy(&suggestions.stdout), expected);
    }

    let _ = fs::remove_dir_all(&dir);
}
