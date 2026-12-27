#!/usr/bin/env python3
"""Runs the operator and the jobs in a real cluster, and checks what the documentation promises.

    python3 tests/k8s/operator_e2e.py path/to/linux/slv      what has just been built
    python3 tests/k8s/operator_e2e.py --chart slv-1.2.3.tgz  a version that was released

Needs Docker, kind, kubectl and helm. The cluster is made for the test, has a kubeconfig of its own,
and is deleted at the end. No other cluster is ever touched.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import http.client
import json
import os
import pathlib
import pty
import re
import select
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from typing import Any, Callable, Iterator

ROOT = pathlib.Path(__file__).resolve().parents[2]
VERSION = "0.0.0-e2e"
IMAGE = "slv-e2e"
OPERATOR = "app=slv-operator"
WORK = pathlib.Path()
CLUSTER = CHART = NODE = ""
SLV: list[str] = []
KEYS: dict[str, tuple[str, str]] = {}
CASES: list[Callable[[], None]] = []


def case(function: Callable[[], None]) -> Callable[[], None]:
    CASES.append(function)
    return function


# ---------------------------------------------------------------- commands


def execute(command: tuple[Any, ...], given: str = "", **env: str) -> subprocess.CompletedProcess:
    everything = {
        **os.environ,
        "KUBECONFIG": str(WORK / "kubeconfig"),
        "HELM_CONFIG_HOME": str(WORK / "helm/config"),
        "HELM_CACHE_HOME": str(WORK / "helm/cache"),
        "HELM_DATA_HOME": str(WORK / "helm/data"),
        "HOME": str(WORK / "home"),
        "SLV_APP_DATA_DIR": str(WORK / "home/slv"),
        "DOCKER_CONFIG": os.environ.get("DOCKER_CONFIG", os.path.expanduser("~/.docker")),
        **env,
    }
    return subprocess.run(
        [str(part) for part in command], input=given, env=everything, capture_output=True, text=True, timeout=400
    )


def run(*command: Any, given: str = "", **env: str) -> str:
    result = execute(command, given, **env)
    assert result.returncode == 0, f"{shown(command)} failed:\n{result.stdout}{result.stderr}"
    return result.stdout


def refused(*command: Any, given: str = "") -> str:
    """The error of a command that must not succeed"""
    result = execute(command, given)
    assert result.returncode != 0, f"{shown(command)} should have failed:\n{result.stdout}"
    return result.stderr


def shown(command: tuple[Any, ...]) -> str:
    return " ".join(str(part)[:80] for part in command)


def kubectl(*args: Any, given: str = "") -> str:
    return run("kubectl", *args, given=given)


def slv(*args: Any, reader: str = "me") -> str:
    return run(*SLV, *args, SLV_ENV_SECRET_KEY=KEYS[reader][1] if reader in KEYS else "")


def eventually(what: str, check: Callable[[], Any], seconds: float = 30) -> Any:
    """Waits until a check returns something that is true"""
    end = time.monotonic() + seconds
    while not (result := check()):
        assert time.monotonic() < end, f"not within {seconds} seconds: {what}"
        time.sleep(0.2)
    return result


# ---------------------------------------------------------------- what is in the cluster


def get(kind: str, name: str, namespace: str = "web") -> dict:
    found = kubectl("get", kind, name, "-n", namespace, "-o", "json", "--ignore-not-found")
    return json.loads(found) if found.strip() else {}


def values(name: str, namespace: str = "web") -> dict[str, str] | None:
    """What is in a secret, or None if there is no such secret"""
    secret = get("secret", name, namespace)
    if not secret:
        return None
    return {key: base64.b64decode(value).decode() for key, value in secret.get("data", {}).items()}


def owners(name: str, namespace: str = "web") -> list[str]:
    references = get("secret", name, namespace)["metadata"].get("ownerReferences", [])
    return [f"{owner['kind']}/{owner['name']}" for owner in references]


def error_of(name: str, namespace: str = "web") -> str:
    return get("slv", name, namespace).get("status", {}).get("error") or ""


def pods() -> list[str]:
    names = kubectl("get", "pods", "-n", "slv", "-l", OPERATOR, "-o", "jsonpath={.items[*].metadata.name}")
    return names.split()


def log(pod: str = "") -> str:
    which = [pod] if pod else ["-l", OPERATOR, "--tail=-1"]
    return execute(("kubectl", "logs", "-n", "slv", *which)).stdout


def times(line: str) -> int:
    return log().splitlines().count(line)


class Vault:
    """A file with a vault, made with the command like by a user"""

    def __init__(
        self,
        name: str,
        secrets: dict[str, str],
        *,
        readers: tuple[str, ...] = ("cluster",),
        namespace: str = "web",
        kind: str = "",
        options: tuple[str, ...] = (),
    ) -> None:
        self.name, self.namespace = name, namespace
        self.path = WORK / f"{namespace}-{name}.slv.yaml"
        self.path.unlink(missing_ok=True)
        keys = [option for reader in ("me", *readers) for option in ("-k", KEYS[reader][0])]
        slv("vault", "new", "-v", self.path, "--name", name, "--k8s-namespace", namespace, *keys, *options)
        if kind:
            self.set_type(kind)
        for key, value in secrets.items():
            self.put(key, value)

    def put(self, key: str, value: str, *options: str) -> None:
        slv("vault", "put", "-v", self.path, "-n", key, "--value", value, "--force", *options)

    def set_type(self, kind: str) -> None:
        said = slv("vault", "update", "-v", self.path, "--k8s-secret-type", kind)
        assert said.split()[-1] == self.name, said

    def grant(self, reader: str) -> None:
        slv("vault", "access", "grant", "-v", self.path, "-k", KEYS[reader][0])

    def apply(self) -> Vault:
        kubectl("apply", "-f", self.path)
        return self

    def becomes(self, expected: dict[str, str], seconds: float = 30) -> None:
        what = f"the secret {self.namespace}/{self.name} is {expected}"
        eventually(what, lambda: values(self.name, self.namespace) == expected, seconds)


def new_environment(name: str) -> None:
    created = run(*SLV, "env", "new", "service", "direct", "--name", name)
    key = {part: re.search(rf"^{part} Key:\s*(\S+)", created, re.M)[1] for part in ("Public", "Secret")}
    KEYS[name] = (key["Public"], key["Secret"])


def new_binding(password: str) -> tuple[str, str]:
    """An environment that is locked with a password. It is made in a container, because on this
    computer the password would end up in the keychain."""
    image = run("helm", "template", "slv", CHART).split("image: ")[1].split()[0]
    pid, terminal = pty.fork()
    if pid == 0:
        os.execvp("docker", ["docker", "run", "--rm", "-it", image, "env", "new", "self", "--name", "x", "--ecc"])
    said, answers = "", 2
    # When the command has ended, Linux reports an error, and macOS returns nothing.
    with contextlib.suppress(OSError):
        while select.select([terminal], [], [], 60)[0]:
            if not (text := os.read(terminal, 4096)):
                break
            said += text.decode(errors="replace")
            if answers and said.rstrip().endswith("Password:"):
                os.write(terminal, f"{password}\r".encode())
                said += "\n"
                answers -= 1
    os.waitpid(pid, 0)
    public = re.search(r"SLV_EPK_[A-Z2-7]+", said)
    binding = re.search(r"SLV_ESB_[A-Z2-7]+", said)
    assert public and binding, f"no binding in: {said}"
    return public[0], binding[0]


INSTALLED: dict[str, Any] = {}


def install(mode: str = "operator", **settings: Any) -> None:
    """Installs or changes SLV with Helm. Nothing happens if it is like that already."""
    wanted = {"mode": mode, **settings}
    if INSTALLED == wanted:
        return
    INSTALLED.clear()
    file = WORK / "values.yaml"
    file.write_text(json.dumps(wanted))
    wait = ["--wait", "--timeout=150s"] if mode == "operator" else []
    run("helm", "upgrade", "--install", "slv", CHART, "-n", "slv", "--reset-values", "-f", file, *wait)
    INSTALLED.update(wanted)
    if mode == "operator":
        operator = settings.get("operator", {})
        only_new_pods(operator.get("replicas", 1))
        if not operator.get("webhook", {}).get("disableAutomaticCertManagement"):
            it_can_be_reached()


def settled(replicas: int = 1) -> None:
    kubectl("rollout", "status", "deploy/slv-operator", "-n", "slv", "--timeout=150s")
    only_new_pods(replicas)
    it_can_be_reached()


def it_can_be_reached() -> None:
    """After a pod is ready, it takes a moment until Kubernetes finds the way to it."""
    probe = WORK / "probe.yaml"
    if not probe.exists():
        Vault("probe", {"A": "1"}).path.rename(probe)
    apply = ("kubectl", "apply", "--dry-run=server", "-f", probe)
    eventually("Kubernetes finds the operator", lambda: "calling webhook" not in execute(apply).stderr, 15)


def only_new_pods(replicas: int) -> None:
    eventually("only the new pods are left", lambda: len(pods()) == replicas, 60)


@contextlib.contextmanager
def somebody_changes_a_vault(may_be_refused: bool = False) -> Iterator[None]:
    """Changes a vault again and again in the meantime. Normally, not a single time may be refused."""
    vault = Vault("steady", {"A": "1"}).apply()
    vault.becomes({"A": "1"})
    stop, problems, count = threading.Event(), [], 0

    def work() -> None:
        nonlocal count
        while not stop.wait(0.25):
            count += 1
            change = ("kubectl", "annotate", "slv", "steady", "-n", "web", f"round=r{count}", "--overwrite")
            result = execute(change)
            if result.returncode:
                problems.append(f"{time.strftime('%X')} {result.stderr.strip()[:400]}")

    thread = threading.Thread(target=work)
    thread.start()
    try:
        yield
    finally:
        stop.set()
        thread.join()
    assert count > 4, f"only {count} changes"
    if problems and not may_be_refused:
        raise AssertionError(f"{len(problems)} of {count} changes were refused, first: {problems[0]}")


# ---------------------------------------------------------------- the operator


@case
def it_starts_with_the_key_in_a_secret() -> None:
    # A key from a file often ends with a new line.
    file = WORK / "key"
    file.write_text(KEYS["cluster"][1] + "\n")
    kubectl("create", "secret", "generic", "slv", "-n", "slv", f"--from-file=SecretKey={file}")
    install()
    cluster = slv("env", "show", "k8s")
    assert KEYS["cluster"][0] in cluster, cluster
    assert f"kind-{CLUSTER}" in cluster, cluster


@case
def a_vault_becomes_a_secret() -> None:
    vault = Vault("shop", {"DATABASE_URL": "postgres://shop:hunter2@db/shop"})
    vault.put("LOG_LEVEL", "info", "--plaintext")
    more = "metadata:\n    labels: {app: shop}\n    annotations:\n        team: web\n"
    vault.path.write_text(vault.path.read_text().replace("metadata:\n    annotations:\n", more, 1))
    vault.apply().becomes({"DATABASE_URL": "postgres://shop:hunter2@db/shop", "LOG_LEVEL": "info"})
    secret = get("secret", "shop")
    assert secret["type"] == "Opaque"
    assert owners("shop") == ["SLV/shop"]
    annotations = secret["metadata"]["annotations"]
    assert set(annotations) == {"team", "slv.sh/version"}, annotations
    assert "labels" not in secret["metadata"]
    assert error_of("shop") == ""


@case
def a_secret_follows_its_vault() -> None:
    vault = Vault("follow", {"A": "1", "B": "2"}).apply()
    vault.becomes({"A": "1", "B": "2"})
    vault.put("A", "changed")
    vault.put("C", "3")
    slv("vault", "rm", "-v", vault.path, "-n", "B")
    vault.apply().becomes({"A": "changed", "C": "3"})
    kubectl("annotate", "slv", "follow", "-n", "web", "team=other")
    has_it = lambda: get("secret", "follow")["metadata"]["annotations"].get("team") == "other"
    eventually("the annotation arrives", has_it)
    time.sleep(2)
    assert times("Created secret: web/follow") == 1
    assert times("Updated secret: web/follow") == 2, "it only writes when something has changed"


@case
def a_secret_is_restored() -> None:
    vault = Vault("restored", {"A": "1"}).apply()
    vault.becomes({"A": "1"})
    kubectl("patch", "secret", "restored", "-n", "web", "-p", '{"stringData":{"A":"hacked","B":"new"}}')
    vault.becomes({"A": "1"})
    kubectl("delete", "secret", "restored", "-n", "web")
    vault.becomes({"A": "1"})


@case
def all_kinds_of_vaults_work() -> None:
    secrets = {"UMLAUTS": "schön 🔑", "MANY_LINES": "one\ntwo\n"}
    Vault("classic", secrets, options=("--ecc",)).apply().becomes(secrets)
    Vault("empty", {}).apply().becomes({})
    certificate = {"tls.crt": "a certificate", "tls.key": "a key"}
    Vault("tls", certificate, kind="kubernetes.io/tls").apply().becomes(certificate)
    assert get("secret", "tls")["type"] == "kubernetes.io/tls"
    kubectl("create", "secret", "generic", "old", "-n", "web", "--from-literal=A=1", "--from-literal=B=2")
    manifest = kubectl("create", "secret", "generic", "old", "-n", "web", "--from-literal=A=1", "--dry-run=client", "-o", "yaml")
    imported = Vault("imported", {})
    run(*SLV, "vault", "update", "-v", imported.path, "--k8s-secret", "-", given=manifest)
    imported.name = "old"
    imported.apply().becomes({"A": "1"})


@case
def a_vault_that_it_cannot_open_is_refused() -> None:
    secret = Vault("refused", {"A": "1"}, readers=())
    reason = refused("kubectl", "apply", "-f", secret.path)
    assert "vault is not accessible by the environment" in reason, reason
    secret.grant("cluster")
    secret.apply().becomes({"A": "1"})
    good = secret.path.read_text()
    for damaged in ("SLV_VSS_AFLGWL75", re.search(r"A: (SLV_VSS_\w+)", good)[1][:-40]):
        secret.path.write_text(re.sub(r"A: SLV_VSS_\w+", f"A: {damaged}", good))
        reason = refused("kubectl", "apply", "-f", secret.path)
        assert "denied the request" in reason, reason
    assert values("refused") == {"A": "1"}


@case
def the_type_of_a_secret_can_change() -> None:
    vault = Vault("typed", {"username": "a", "password": "b"}).apply()
    vault.becomes({"username": "a", "password": "b"})
    kubectl("label", "secret", "typed", "-n", "web", "keep=me")
    vault.set_type("kubernetes.io/basic-auth")
    vault.put("password", "new")
    vault.apply().becomes({"username": "a", "password": "new"})
    secret = get("secret", "typed")
    assert secret["type"] == "kubernetes.io/basic-auth"
    assert secret["metadata"]["labels"] == {"keep": "me"}
    assert error_of("typed") == ""
    kubectl("patch", "secret", "typed", "-n", "web", "-p", '{"immutable":true}')
    vault.put("password", "newer")
    vault.apply().becomes({"username": "a", "password": "newer"})


@case
def a_secret_without_an_owner_is_taken_over() -> None:
    kubectl("create", "secret", "generic", "before", "-n", "web", "--from-literal=old=1")
    kubectl("label", "secret", "before", "-n", "web", "keep=me")
    Vault("before", {"A": "1"}).apply().becomes({"A": "1"})
    assert owners("before") == ["SLV/before"]
    assert get("secret", "before")["metadata"]["labels"] == {"keep": "me"}


@case
def a_secret_of_somebody_else_is_left_alone() -> None:
    def belongs_to(owner: str) -> None:
        kubectl("create", "configmap", owner, "-n", "web")
        reference = {
            "apiVersion": "v1", "kind": "ConfigMap", "name": owner, "controller": True,
            "uid": get("configmap", owner)["metadata"]["uid"],
        }
        patch = json.dumps({"metadata": {"ownerReferences": [reference]}})
        kubectl("patch", "secret", "taken", "-n", "web", "--type=merge", "-p", patch)

    kubectl("create", "secret", "generic", "taken", "-n", "web", "--from-literal=keep=me")
    belongs_to("first")
    vault = Vault("taken", {"A": "1"}).apply()
    reason = "the secret taken is already controlled by ConfigMap/{}"
    eventually("the reason is in the status", lambda: error_of("taken") == reason.format("first"))
    belongs_to("second")
    eventually("the status has the latest reason", lambda: error_of("taken") == reason.format("second"))
    assert values("taken") == {"keep": "me"}
    kubectl("delete", "secret", "taken", "-n", "web")
    vault.becomes({"A": "1"}, seconds=5)
    eventually("the reason is gone", lambda: error_of("taken") == "")


@case
def a_deleted_vault_takes_its_secret_along() -> None:
    for how in ("background", "foreground"):
        vault = Vault(f"gone-{how}", {"A": "1"}).apply()
        vault.becomes({"A": "1"})
        kubectl("delete", "slv", vault.name, "-n", "web", f"--cascade={how}", "--timeout=30s")
        eventually("the secret is gone", lambda: values(vault.name) is None)
        time.sleep(1)
        assert values(vault.name) is None, "the secret has come back"
        assert times(f"Created secret: web/{vault.name}") == 1, how
    vault = Vault("kept", {"A": "1"}).apply()
    vault.becomes({"A": "1"})
    kubectl("delete", "slv", "kept", "-n", "web", "--cascade=orphan")
    time.sleep(1)
    assert values("kept") == {"A": "1"}
    assert owners("kept") == []
    vault.apply()
    eventually("the vault has its secret again", lambda: owners("kept") == ["SLV/kept"])


@case
def a_vault_can_be_replaced_at_once() -> None:
    vault = Vault("replaced", {"A": "1"}).apply()
    vault.becomes({"A": "1"})
    vault.put("A", "2")
    kubectl("replace", "--force", "-f", vault.path)
    uid = get("slv", "replaced")["metadata"]["uid"]

    def owned_by_the_new_one() -> bool:
        references = get("secret", "replaced").get("metadata", {}).get("ownerReferences", [])
        return [owner["uid"] for owner in references] == [uid]

    eventually("the secret belongs to the new vault", owned_by_the_new_one)
    time.sleep(2)
    assert owned_by_the_new_one() and values("replaced") == {"A": "2"}
    assert error_of("replaced") == ""


@case
def its_own_secrets_are_safe() -> None:
    for name in ("slv", "slv-webhook-server-cert"):
        vault = Vault(name, {"SecretKey": "overwritten"}, namespace="slv")
        reason = refused("kubectl", "apply", "-f", vault.path)
        assert f"SLV needs the secret {name}" in reason, reason
    assert values("slv", "slv")["SecretKey"].strip() == KEYS["cluster"][1]


@case
def many_vaults_at_once() -> None:
    kubectl("create", "namespace", "many")
    text = Vault("many-x", {"A": "1", "B": "2"}, namespace="many").path.read_text()
    manifests = "\n---\n".join(text.replace("many-x", f"many-{i}") for i in range(150))
    kubectl("apply", "-f", "-", given=manifests)
    names = lambda: kubectl("get", "secrets", "-n", "many", "-o", "name").split()
    eventually("all vaults have their secrets", lambda: len(names()) == 150, 90)

    # What happens while nobody is there is made up for later.
    kubectl("scale", "deploy/slv-operator", "-n", "slv", "--replicas=0")
    eventually("the operator is gone", lambda: not pods())
    kubectl("delete", "secret", "-n", "many", "many-7", "many-77", "many-149")
    kubectl("scale", "deploy/slv-operator", "-n", "slv", "--replicas=1")
    settled()
    eventually("the deleted secrets are back", lambda: len(names()) == 150, 60)
    started = time.monotonic()
    kubectl("delete", "namespace", "many", "--timeout=90s")
    assert time.monotonic() - started < 60


@case
def it_stops_quickly_even_if_it_is_busy() -> None:
    with somebody_changes_a_vault(may_be_refused=True):
        for _ in range(4):
            started = time.monotonic()
            kubectl("delete", "pod", "-n", "slv", *pods())
            seconds = time.monotonic() - started
            assert seconds < 15, f"it took {seconds:.0f} seconds, so it had to be killed"
            settled()


@case
def health_and_metrics() -> None:
    pod = pods()[0]
    ask = lambda port, path: kubectl("get", "--raw", f"/api/v1/namespaces/slv/pods/http:{pod}:{port}/proxy{path}")
    assert ask(8081, "/healthz") == "ok"
    assert ask(8081, "/readyz") == "ok"
    metrics = dict(line.split() for line in ask(8080, "/metrics").splitlines() if not line.startswith("#"))
    assert metrics["slv_operator_up"] == "1"
    assert int(metrics["slv_reconciles_total"]) > 0
    assert {"slv_reconcile_errors_total", "slv_reconcile_retries_total"} <= set(metrics)


@case
def an_upgrade_changes_nothing_else() -> None:
    Vault("upgrade", {"A": "1"}).apply().becomes({"A": "1"})
    bundle = lambda: get("validatingwebhookconfiguration", "slv-operator-validating-webhook")["webhooks"][0][
        "clientConfig"
    ].get("caBundle")
    before = bundle()
    install(operator={"webhook": {"validatingWebhookConfigAnnotations": {"team": "x"}}}, podLabels={"team": "x"})
    assert before and bundle() == before
    Vault("upgrade", {"A": "2"}).apply().becomes({"A": "2"})


@case
def a_vault_can_be_deleted_even_if_it_cannot_be_opened_any_more() -> None:
    install()
    vault = Vault("locked-out", {"A": "1"}).apply()
    vault.becomes({"A": "1"})
    kubectl("create", "secret", "generic", "other", "-n", "slv", f"--from-literal=SecretKey={KEYS['other'][1]}")
    install(k8sSecret="other")
    assert KEYS["other"][0] in slv("env", "show", "k8s")
    reason = "vault is not accessible by the environment"
    eventually("the reason is in the status", lambda: error_of("locked-out") == reason)
    assert values("locked-out") == {"A": "1"}, "the secret stays"
    kubectl("delete", "slv", "locked-out", "-n", "web", "--cascade=foreground", "--timeout=30s")
    eventually("the secret is gone", lambda: values("locked-out") is None)


# ---------------------------------------------------------------- other ways to run it


def leader() -> str:
    """The pod that leads. What comes behind its name was a number up to v0.28.0."""
    holder = get("lease", "736c7673.slv.sh", "slv")["spec"]["holderIdentity"]
    return re.split(r"_|-(?=\d+$)", holder)[0]


@contextlib.contextmanager
def forwarded(pod: str, port: int) -> Iterator[int]:
    """A port on this computer that leads to one of a pod. For the pod, all of that is a single client."""
    command = ("kubectl", "port-forward", "-n", "slv", f"pod/{pod}", f":{port}")
    kubeconfig = {**os.environ, "KUBECONFIG": str(WORK / "kubeconfig")}
    quiet = subprocess.DEVNULL
    process = subprocess.Popen(command, env=kubeconfig, stdout=subprocess.PIPE, stderr=quiet, text=True)
    try:
        yield int(re.search(r"127\.0\.0\.1:(\d+)", process.stdout.readline())[1])
    finally:
        process.terminate()
        process.wait()


def answer_to_a_huge_request(pod: str) -> int | None:
    trust_all = ssl._create_unverified_context()
    # If the pod hangs up, `kubectl port-forward` ends too. So every request needs its own.
    with forwarded(pod, 9443) as port:
        client = http.client.HTTPSConnection("127.0.0.1", port, context=trust_all, timeout=20)
        with contextlib.closing(client), contextlib.suppress(OSError):
            client.putrequest("POST", "/validate")
            client.putheader("Content-Length", str(8 * 1024 * 1024))
            client.endheaders()
            return client.getresponse().status
    return None


@case
def nobody_can_keep_the_check_busy() -> None:
    install()
    pod = pods()[0]
    with somebody_changes_a_vault():
        # More connections than one client may have, and none of them ever says anything.
        with forwarded(pod, 9443) as port:
            silent = [socket.create_connection(("127.0.0.1", port)) for _ in range(300)]
            time.sleep(6)
            for connection in silent:
                connection.close()
        # More than a vault can ever have. The connections above take a moment to go away, and until
        # then, there is no place for another one.
        eventually("a request is refused for its size", lambda: answer_to_a_huge_request(pod) == 413)
    assert pods() == [pod], "the operator has to survive that"
    restarts = get("pod", pod, "slv")["status"]["containerStatuses"][0]["restartCount"]
    assert restarts == 0


@case
def replicas_take_turns() -> None:
    install(operator={"replicas": 2})
    is_new = lambda old: leader() not in ("", old)
    with somebody_changes_a_vault():
        old = eventually("there is a leader", leader)
        kubectl("delete", "pod", "-n", "slv", old, "--wait=false")
        eventually("another replica takes over at once", lambda: is_new(old), 10)
        settled(2)
        kubectl("rollout", "restart", "deploy/slv-operator", "-n", "slv")
        settled(2)

    # The leader freezes, for example with its machine. When it wakes up, it has to notice that.
    old = eventually("there is a leader", leader)
    containers = json.loads(on_node("crictl", "ps", "-o", "json"))["containers"]
    container = next(c["id"] for c in containers if c["labels"]["io.kubernetes.pod.name"] == old)
    pid = json.loads(on_node("crictl", "inspect", container))["info"]["pid"]
    on_node("kill", "-STOP", pid)
    eventually("another replica takes over", lambda: is_new(old), 40)
    on_node("kill", "-CONT", pid)
    eventually("the old leader steps back", lambda: "lost leadership" in log(old))
    Vault("after", {"A": "1"}).apply().becomes({"A": "1"})


def on_node(*command: Any) -> str:
    return run("docker", "exec", NODE, *command)


@case
def the_check_can_be_turned_off() -> None:
    install(operator={"webhook": {"enabled": False}})
    vault = Vault("unchecked", {"A": "1"}, readers=()).apply()
    reason = "vault is not accessible by the environment"
    eventually("the reason is in the status", lambda: error_of("unchecked") == reason)
    assert values("unchecked") is None
    vault.grant("cluster")
    vault.apply().becomes({"A": "1"})
    eventually("the reason is gone", lambda: error_of("unchecked") == "")


@case
def certificates_are_renewed_without_a_gap() -> None:
    kubectl("delete", "secret", "slv-webhook-server-cert", "-n", "slv", "--ignore-not-found")
    lifetimes = {
        "SLV_CA_CERT_DURATION": "240s",
        "SLV_SERVER_CERT_DURATION": "240s",
        "SLV_LOOKAHEAD_INTERVAL": "210s",
        "SLV_ROTATION_CHECK_FREQUENCY": "3s",
    }
    install(env=[{"name": name, "value": value} for name, value in lifetimes.items()])
    secret = lambda: get("secret", "slv-webhook-server-cert", "slv")["data"]["ca.crt"]
    with somebody_changes_a_vault():
        for _ in range(2):
            old = secret()
            eventually("there is a new authority", lambda: secret() != old, 90)
            time.sleep(15)


@case
def a_deleted_certificate_comes_back() -> None:
    install()
    there_is_one = lambda: get("secret", "slv-webhook-server-cert", "slv").get("data", {}).get("tls.crt")
    with somebody_changes_a_vault():
        kubectl("delete", "secret", "slv-webhook-server-cert", "-n", "slv")
        eventually("there is a new certificate", there_is_one, 15)
        time.sleep(3)
    # The same while the operator is away
    kubectl("scale", "deploy/slv-operator", "-n", "slv", "--replicas=0")
    eventually("the operator is gone", lambda: not pods())
    kubectl("delete", "secret", "slv-webhook-server-cert", "-n", "slv")
    kubectl("scale", "deploy/slv-operator", "-n", "slv", "--replicas=1")
    settled()
    Vault("again", {"A": "1"}).apply().becomes({"A": "1"})


@case
def the_service_can_get_another_name() -> None:
    install(operator={"webhook": {"serviceName": "another-service"}})
    accepted = lambda: not execute(("kubectl", "apply", "-f", vault.path)).returncode
    vault = Vault("renamed", {"A": "1"})
    eventually("the certificate has the new name", accepted, 15)
    vault.becomes({"A": "1"})


@case
def a_certificate_of_your_own() -> None:
    folder = WORK / "own"
    folder.mkdir()
    openssl = lambda *args: run("openssl", *args)
    name = "slv-webhook-service.slv.svc"
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", folder / "tls.key", "-out", folder / "tls.crt",
            "-days", "2", "-subj", f"/CN={name}", "-addext", f"subjectAltName=DNS:{name}")
    kubectl("create", "secret", "tls", "own", "-n", "slv", f"--cert={folder / 'tls.crt'}", f"--key={folder / 'tls.key'}")
    where = "/tmp/k8s-webhook-server/serving-certs"
    install(operator={
        "webhook": {"disableAutomaticCertManagement": True},
        "volumes": [{"name": "own", "secret": {"secretName": "own"}}],
        "volumeMounts": [{"name": "own", "mountPath": where, "readOnly": True}],
    })
    bundle = base64.b64encode((folder / "tls.crt").read_bytes()).decode()
    patch = [{"op": "replace", "path": "/webhooks/0/clientConfig/caBundle", "value": bundle}]
    config = "slv-operator-validating-webhook"
    kubectl("patch", "validatingwebhookconfiguration", config, "--type=json", "-p", json.dumps(patch))
    it_can_be_reached()
    Vault("own-certificate", {"A": "1"}).apply().becomes({"A": "1"})
    # And back. The leader has no use for a certificate from SLV, so the new pod has to make it.
    install()
    Vault("own-certificate", {"A": "2"}).apply().becomes({"A": "2"})


@case
def a_binding_instead_of_a_key() -> None:
    password = "Correct-Horse-7-Battery"
    KEYS["bound"] = new_binding(password)
    env = [{"name": "SLV_ENV_SECRET_PASSWORD", "value": password}]
    install(secretBinding=KEYS["bound"][1], env=env)
    Vault("bound", {"A": "1"}, readers=("bound",)).apply().becomes({"A": "1"})
    kubectl("create", "secret", "generic", "binding", "-n", "slv", f"--from-literal=SecretBinding={KEYS['bound'][1]}")
    install(k8sSecret="binding", env=env)
    Vault("bound", {"A": "2"}, readers=("bound",)).apply().becomes({"A": "2"})


@case
def a_replica_can_be_added_by_hand() -> None:
    """The last one with an operator, because the number belongs to `kubectl` from now on. Helm would
    refuse to change it."""
    install()
    kubectl("scale", "deploy/slv-operator", "-n", "slv", "--replicas=2")
    settled(2)
    led = [pod for pod in pods() if "acquired leadership" in log(pod)]
    assert led == [leader()], f"{led} instead of {leader()}"
    Vault("by-hand", {"A": "1"}).apply().becomes({"A": "1"})
    assert times("Created secret: web/by-hand") == 1
    kubectl("scale", "deploy/slv-operator", "-n", "slv", "--replicas=1")
    settled()
    Vault("by-hand", {"A": "2"}).apply().becomes({"A": "2"})


@case
def a_missing_key_is_explained() -> None:
    install("job", k8sSecret="nowhere", job={"name": "no-key", "backoffLimit": 0})
    eventually("the job has failed", lambda: get("job", "no-key", "slv").get("status", {}).get("failed"), 60)
    said = kubectl("logs", "job/no-key", "-n", "slv", "--all-containers")
    assert "there is no secret nowhere in the namespace slv" in said, said


# ---------------------------------------------------------------- without an operator


def job_log(name: str, result: str) -> str:
    finished = lambda: any(
        condition["type"] == result and condition["status"] == "True"
        for condition in get("job", name, "slv").get("status", {}).get("conditions", [])
    )
    eventually(f"the job {name} is {result}", finished, 90)
    return kubectl("logs", f"job/{name}", "-n", "slv")


@case
def a_job_writes_all_secrets_once() -> None:
    kubectl("delete", "slv", "--all", "-A")
    install("job", job={"name": "slv-1", "backoffLimit": 0})
    assert job_log("slv-1", "Complete")
    good = Vault("job-good", {"A": "1"}).apply()
    bad = Vault("job-bad", {"A": "1"}, readers=()).apply()
    install("job", job={"name": "slv-2", "backoffLimit": 0})
    said = job_log("slv-2", "Failed")
    assert "Created secret: web/job-good" in said, said
    assert "failed for web/job-bad: vault is not accessible by the environment" in said, said
    assert "1 of 2 vaults did not become a secret" in said, said
    assert values("job-good") == {"A": "1"}
    assert owners("job-good") == []

    bad.grant("cluster")
    bad.apply()
    good.put("A", "2")
    good.apply()
    install("job", job={"name": "slv-3"})
    said = job_log("slv-3", "Complete")
    assert "Updated secret: web/job-good" in said and "Created secret: web/job-bad" in said, said
    kubectl("delete", "slv", "job-bad", "-n", "web")
    assert values("job-bad") == {"A": "1"}, "a job never deletes a secret"


@case
def a_cron_job_does_the_same_again_and_again() -> None:
    install("cronjob", cronjob={"schedule": "0 0 1 1 *"})
    Vault("cron", {"A": "1"}).apply()
    kubectl("create", "job", "now", "-n", "slv", "--from=cronjob/slv-cronjob")
    assert "Created secret: web/cron" in job_log("now", "Complete")
    assert values("cron") == {"A": "1"}


@case
def the_operator_takes_over_from_a_job() -> None:
    install()
    eventually("the secret has an owner", lambda: owners("cron") == ["SLV/cron"])
    kubectl("delete", "secret", "cron", "-n", "web")
    eventually("the secret is restored", lambda: values("cron") == {"A": "1"})


@case
def nothing_is_left_after_uninstalling() -> None:
    assert values("cron") == {"A": "1"}
    run("helm", "uninstall", "slv", "-n", "slv", "--wait")
    INSTALLED.clear()
    eventually("the vaults and their secrets are gone", lambda: values("cron") is None)
    everything = "crd,clusterrole,clusterrolebinding,validatingwebhookconfiguration"
    left = lambda: [line for line in kubectl("get", everything, "-o", "name").splitlines() if "slv" in line]
    eventually("nothing is left", lambda: not left())
    assert values("slv", "slv"), "the key belongs to the user"


# ---------------------------------------------------------------- the test itself


def prepare(options: argparse.Namespace) -> None:
    global CLUSTER, CHART, NODE, SLV
    CLUSTER = options.cluster or f"slv-e2e-{os.getpid()}"
    NODE = f"{CLUSTER}-control-plane"
    (WORK / "home").mkdir()
    image = ""
    if options.chart:
        CHART = str(pathlib.Path(options.chart).resolve())
    else:
        print("preparing the image and the chart", flush=True)
        context = WORK / "image"
        arch = run("docker", "version", "--format", "{{.Server.Arch}}").strip()
        binary = context / f"dist/slv_linux_{arch}/slv"
        binary.parent.mkdir(parents=True)
        shutil.copy(options.binary, binary)
        binary.chmod(0o755)
        shutil.copy(ROOT / "Dockerfile", context)
        image = f"{IMAGE}:{VERSION}"
        run("docker", "build", "--platform", f"linux/{arch}", "-t", image, context)
        CHART = run(ROOT / "scripts/package-chart.sh", VERSION, IMAGE, WORK / "chart").strip()
    SLV = options.slv.split() if options.slv else [str(pathlib.Path(options.binary).resolve())]
    if CLUSTER in run("kind", "get", "clusters").split():
        (WORK / "kubeconfig").write_text(run("kind", "get", "kubeconfig", "--name", CLUSTER))
        execute(("helm", "uninstall", "slv", "-n", "slv", "--wait"))
        kubectl("delete", "namespace", "slv", "web", "many", "--ignore-not-found")
    else:
        print("creating the cluster", flush=True)
        run("kind", "create", "cluster", "--name", CLUSTER, "--wait", "120s")
    if image:
        run("kind", "load", "docker-image", image, "--name", CLUSTER)
    for namespace in ("slv", "web"):
        kubectl("create", "namespace", namespace)
    # SLV has to work under the strictest rules that Kubernetes knows.
    kubectl("label", "namespace", "slv", "pod-security.kubernetes.io/enforce=restricted")
    for name in ("me", "cluster", "other"):
        new_environment(name)


def explain() -> None:
    print("--- the operator says")
    print("\n".join(line[:300] for line in log().splitlines()[-30:]))
    print("--- pods and events")
    print(execute(("kubectl", "get", "pods", "-n", "slv")).stdout)
    events = execute(("kubectl", "get", "events", "-n", "slv", "--sort-by=.lastTimestamp")).stdout
    print("\n".join(line[:300] for line in events.splitlines()[-12:]), flush=True)


def main() -> int:
    global WORK
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", nargs="?", help="static Linux binary for the cluster")
    parser.add_argument("--chart", help="a packaged chart whose image is public, instead of a binary")
    parser.add_argument("--slv", help="the command to use on this computer, if the binary doesn't run here")
    parser.add_argument("--cluster", help="use this kind cluster, and keep it")
    parser.add_argument("--only", default="", help="the first case, and those whose name contains this")
    options = parser.parse_args()
    if not (options.binary or (options.chart and options.slv)):
        parser.error("either a binary, or --chart and --slv")
    failures = 0
    with tempfile.TemporaryDirectory(prefix="slv-e2e-") as folder:
        WORK = pathlib.Path(folder)
        try:
            prepare(options)
            for check in CASES:
                name = check.__name__.replace("_", " ")
                if options.only not in name and check is not CASES[0]:
                    continue
                started = time.monotonic()
                try:
                    check()
                except Exception as error:  # one broken case must not hide the others
                    failures += 1
                    print(f"FAILED  {name}: {error}", flush=True)
                    explain()
                else:
                    print(f"ok      {name} ({time.monotonic() - started:.0f} s)", flush=True)
        finally:
            if not options.cluster:
                execute(("kind", "delete", "cluster", "--name", CLUSTER))
    print(f"operator in a cluster: {f'{failures} failed' if failures else 'ok'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
