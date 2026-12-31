#!/usr/bin/env python3
"""Uses `slv web` like a person does: in a browser, with the terminal next to it.

    python3 tests/web/web.py path/to/slv                  in all three browsers
    python3 tests/web/web.py path/to/slv firefox team     only one of them, and only some of the tests

It needs Playwright and its browsers:

    python3 -m pip install playwright==1.66.1
    python3 -m playwright install --with-deps chromium firefox webkit
"""
from __future__ import annotations

import contextlib
import functools
import http.server
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from collections.abc import Callable, Iterator

from playwright.sync_api import Browser, Locator, Page, expect, sync_playwright

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import gitserver  # noqa: E402
from program import Program, command  # noqa: E402

# A busy computer without a graphics card takes its time.
expect.set_options(timeout=15_000)

BIN = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/slv").resolve()
KINDS = ["chromium", "firefox", "webkit"]
PASSWORD = "Sunny-Harbor-42"
# No test may get to the clipboard of whoever runs it.
CLIPBOARD = """
const clipboard = {
  write: async ([item]) => { window.copied = await (await item.getType('text/plain')).text(); },
  writeText: async (text) => { window.copied = text; },
};
Object.defineProperty(navigator, 'clipboard', { value: clipboard, configurable: true });
"""


class Home:
    """An empty home folder, with what SLV keeps in it"""

    def __init__(self, base: pathlib.Path) -> None:
        self.base = base
        self.work = base / "work"
        for name in ("home", "app", "work"):
            (base / name).mkdir()
        self.env = {name: value for name, value in os.environ.items() if not name.startswith(("SLV_", "SSH_"))}
        # As if somebody was connected with SSH, SLV leaves the browser and the clipboard alone.
        self.env.update(HOME=str(base / "home"), SLV_APP_DATA_DIR=str(base / "app"), SSH_TTY="/dev/pts/9")

    def slv(self, *arguments: str, given: str = "", **more: str) -> str:
        result = subprocess.run(
            [*command(BIN), *arguments], cwd=self.work, env={**self.env, **more}, input=given,
            capture_output=True, text=True, timeout=60,
        )
        assert result.returncode == 0, f"{arguments}: {result.stdout}{result.stderr}"
        return result.stdout

    def new_environment(self, name: str, *options: str) -> tuple[str, str]:
        """The public and the secret key"""
        created = self.slv("env", "new", "service", "direct", "--name", name, "--ecc", *options)
        fields = dict(line.split(":", 1) for line in created.splitlines() if ":" in line)
        return fields["Public Key"].strip(), fields["Secret Key"].strip()


class Visit:
    """A browser that is connected to SLV"""

    def __init__(self, browser: Browser, program: Program, **settings: object) -> None:
        self.program = program
        settings = {"reduced_motion": "reduce", "viewport": {"width": 1280, "height": 860}, **settings}
        self.context = browser.new_context(**settings)
        self.context.add_init_script(CLIPBOARD)
        self.context.set_default_timeout(15_000)
        self.problems: list[str] = []
        self.page = self.new_page()

    def new_page(self) -> Page:
        page = self.context.new_page()
        page.on("pageerror", lambda error: self.problems.append(f"error: {error}"))
        page.on("console", lambda message: message.type == "error" and self.problems.append(f"console: {message.text}"))
        page.on("request", lambda request: self.check_address(request.url))
        return page

    def check_address(self, address: str) -> None:
        if not re.match(r"(http://127\.0\.0\.1:\d+/|data:|blob:)", address):
            self.problems.append(f"the page asks {address}")

    def enter(self, link: str | None = None) -> str:
        """Compares the ID on both sides, and confirms it"""
        self.page.goto(link or self.program.link())
        shown = self.page.locator(".session-id")
        expect(shown).to_be_visible()
        wanted = shown.get_attribute("aria-label").removeprefix("Session ID: ").replace(" ", "")
        session_id = self.program.confirm()
        assert session_id.replace("-", "") == wanted, f"{session_id} is not {wanted}"
        expect(self.page.locator("main .page")).to_be_visible()
        return session_id

    def go(self, view: str) -> None:
        self.page.locator(f".top nav [data-view={view}]").click()
        expect(self.page.locator(f"main[data-view={view}] .page")).to_be_visible()

    def dialog(self) -> Locator:
        return self.page.locator("dialog.sheet").last

    def submit(self) -> None:
        """Presses the main button, after which the dialog closes"""
        self.dialog().locator("button[type=submit]").click()
        try:
            expect(self.page.locator("dialog.sheet")).to_have_count(0)
        except AssertionError as error:
            raise AssertionError(f"the dialog is still there: {self.dialog().inner_text()}") from error

    def menu(self, action: str) -> Locator:
        self.page.locator(".menu summary").click()
        self.page.locator(f"[data-do={action}]").click()
        return self.dialog()

    def hears(self, text: str | re.Pattern[str]) -> None:
        """Waits for a message at the edge of the page"""
        expect(self.page.locator(".toast", has_text=text).first).to_be_visible()

    def close(self) -> None:
        self.context.close()
        assert not self.problems, "\n".join(self.problems)


@contextlib.contextmanager
def visiting(browser: Browser, home: Home, *options: str, enters: bool = True, more: dict[str, str] | None = None, **settings: object) -> Iterator[Visit]:
    program = Program(BIN, home.work, {**home.env, **(more or {})}, *options)
    try:
        visit = Visit(browser, program, **settings)
        if enters:
            visit.enter()
        yield visit
        visit.close()
    finally:
        program.stop()


def secret(page: Page, name: str) -> Locator:
    return page.locator(f'.secret[data-key="{name}"]')


def put(page: Page, name: str, value: str) -> None:
    page.locator(".add-name").fill(name)
    page.locator(".add-form textarea").fill(value)
    page.locator(".add-form textarea").press("Enter")
    expect(secret(page, name)).to_be_visible()
    expect(page.locator(".add-form textarea")).to_have_value("")


def newcomer(browser: Browser, home: Home) -> None:
    """From an empty folder to the first secrets, with all animations"""
    with visiting(browser, home, reduced_motion="no-preference") as visit:
        page, program = visit.page, visit.program
        expect(page.locator("h1")).to_have_text("Four steps to your first secret")
        page.locator(".tour-steps [data-do=new-self]").click()
        visit.dialog().locator("[name=name]").fill("alice")
        visit.dialog().locator("[name=email]").fill("alice@example.com")
        visit.dialog().locator("button[type=submit]").click()
        expect(page.locator(".terminal-wait")).to_be_visible()
        program.wait_for("New password for alice")
        program.wait_for("It needs at least 10 characters")
        program.press("weak\r")
        program.wait_for("Try again: the password still needs at least 10 characters")
        program.press(f"{PASSWORD}\r")
        program.wait_for("The same password again")
        program.press(f"{PASSWORD}\r")
        program.wait_for("Remember this password?")
        program.press("\x1b")
        expect(visit.dialog().locator("h2").first).to_have_text("alice is ready")
        assert PASSWORD not in page.content() and PASSWORD not in program.text()
        page.keyboard.press("Escape")
        expect(page.locator(".session-pill")).to_have_text("alice")

        page.locator(".tour-steps .now [data-do=new-vault]").click()
        visit.dialog().locator("[name=name]").fill("shop")
        expect(visit.dialog().locator(".draft")).to_contain_text("alice")
        visit.submit()
        expect(page.locator("h1")).to_have_text("shop")
        expect(page.locator(".reader.me")).to_contain_text("alice")

        value = "postgres://shop:hunter2@db/shop"
        put(page, "DATABASE_URL", value)
        file = home.work / "shop.slv.yaml"
        assert "hunter2" not in file.read_text() and "DATABASE_URL" in file.read_text()
        expect(page.locator(".next-steps")).to_contain_text("git add shop.slv.yaml")
        assert get(home, "DATABASE_URL") == value
        shown = secret(page, "DATABASE_URL").locator("[data-value]")
        expect(shown).to_contain_text("SLV_VSS_")
        secret(page, "DATABASE_URL").locator(".eye").click()
        expect(shown).to_have_text(value)
        secret(page, "DATABASE_URL").locator(".eye").click()
        expect(shown).to_contain_text("SLV_VSS_")
        assert "hunter2" not in page.content(), "a hidden value is still in the page"
        secret(page, "DATABASE_URL").locator(".eye").click()
        expect(shown).to_have_text(value)
        page.evaluate("Object.defineProperty(document, 'hidden', { value: true, configurable: true }); document.dispatchEvent(new Event('visibilitychange'))")
        assert "hunter2" not in page.content(), "the value is still there after somebody has gone to another tab"
        page.evaluate("delete document.hidden")

        page.locator(".add-name").fill("DATABASE_URL")
        expect(page.locator(".add-form [type=submit]")).to_have_text("Encrypt and replace")
        area = page.locator(".add-form textarea")
        area.fill("first line")
        area.press("Shift+Enter")
        area.press_sequentially("second line")
        area.press("Enter")
        visit.hears("Replaced DATABASE_URL")
        assert get(home, "DATABASE_URL") == "first line\nsecond line"
        secret(page, "DATABASE_URL").locator(".eye").click()
        expect(shown).to_have_text("first line\nsecond line", use_inner_text=True)
        time.sleep(1)
        expect(shown).to_have_text("first line\nsecond line", use_inner_text=True)

        secret(page, "DATABASE_URL").locator("[data-do=secret-copy]").click()
        visit.hears("Copied DATABASE_URL")
        assert page.evaluate("copied") == "first line\nsecond line"
        secret(page, "DATABASE_URL").locator("[data-do=secret-remove]").click()
        visit.submit()
        expect(secret(page, "DATABASE_URL")).to_have_count(0)
        assert "DATABASE_URL" not in file.read_text()
        for entry in ("created", "added", "shown", "copied", "changed", "removed"):
            program.wait_for(re.compile(rf"\d\d:\d\d  {entry}\s"))
        check_traces(page, program)

        program.press("\x03")
        expect(page.locator("h1")).to_have_text("SLV has ended")
        assert program.process.wait(5) == 0, f"ended with {program.process.returncode}"
        content = page.content()
        assert not [word for word in ("shop", "alice", "SLV_VPK") if word in content], "the page still knows something"

    # The next time, SLV asks for the password. Without it, somebody can only add secrets.
    program = Program(BIN, home.work, home.env)
    try:
        program.wait_for("Password of your environment alice")
        program.press("\x1b")
        visit = Visit(browser, program, reduced_motion="no-preference")
        visit.enter()
        page = visit.page
        page.locator(".vault-card").click()
        expect(page.locator(".advice")).to_contain_text("Your environment alice isn’t open")
        put(page, "ADDED_BLIND", "value")
        expect(secret(page, "ADDED_BLIND").locator(".eye")).to_be_disabled()
        page.locator("[data-do=open-environment]").click()
        program.wait_for("Password of your environment alice")
        program.press("not the password\r")
        program.wait_for("That wasn't the password")
        program.press(f"{PASSWORD}\r")
        # On some systems, SLV can keep it, and asks for that.
        with contextlib.suppress(AssertionError):
            program.wait_for("Remember this password?", 2)
            program.press("\x1b")
        visit.hears("alice is open now")
        expect(page.locator(".advice")).to_have_count(0)
        secret(page, "ADDED_BLIND").locator(".eye").click()
        expect(secret(page, "ADDED_BLIND").locator("[data-value]")).to_have_text("value")
        visit.close()
    finally:
        program.stop()


def get(home: Home, name: str, vault: str = "shop.slv.yaml") -> str:
    return home.slv("vault", "get", "-v", vault, "-n", name, SLV_ENV_SECRET_PASSWORD=PASSWORD).rstrip("\n")


def check_traces(page: Page, program: Program) -> None:
    """Whoever uses the browser later finds nothing."""
    assert re.fullmatch(r"http://127\.0\.0\.1:\d+/", page.url), page.url
    kept = page.evaluate("() => [Object.keys(localStorage), Object.keys(sessionStorage), document.cookie, Object.keys(history.state)]")
    assert kept == [[], [], "", ["position"]], kept
    assert "://" not in program.text(), "the link is still on the screen"


def team(browser: Browser, home: Home) -> None:
    """A profile in a Git repository, readers, files, and what others do in the meantime"""
    repositories = home.base / "git"
    repositories.mkdir()
    gitserver.make_repository(repositories)
    server = gitserver.serve(repositories)
    address = f"http://127.0.0.1:{server.server_port}/team.git"
    alice_key, alice = home.new_environment("alice")
    stranger, _ = home.new_environment("stranger")
    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice}) as visit:
        page = visit.page
        visit.go("profiles")
        page.locator(".book-empty [data-do=new-profile]").click()
        form = visit.dialog()
        form.locator("[name=name]").fill("team")
        expect(form.locator("[name=token]")).to_be_hidden()
        form.locator("[name=repo]").fill("http://git.example.com/team.git")
        form.locator("[name=username]").fill("alice")
        form.locator("[name=token]").fill("not-a-real-token")
        form.locator("button[type=submit]").click()
        expect(visit.dialog().locator("h2").first).to_have_text("Send the credentials without encryption?")
        page.keyboard.press("Escape")
        expect(visit.dialog().locator("h2").first).to_have_text("New profile")
        form.locator("[name=repo]").fill(address)
        form.locator(".more-options summary").click()
        form.locator("[name=committer-name]").fill("Alice")
        form.locator("[name=committer-email]").fill("alice@example.com")
        visit.submit()
        expect(page.locator(".profile-card.active")).to_contain_text("team")
        kept = "".join(file.read_text(errors="replace") for file in (home.base / "app").rglob("*") if file.is_file())
        assert "not-a-real-token" not in kept, "the token is on the disk"

        visit.go("environments")
        for name, email in (("ci", "ops@example.com"), ("prod", "ops@example.com"), ("bob", "bob@example.com")):
            page.locator("[data-do=new-environment]").click()
            visit.dialog().locator("[name=name]").fill(name)
            visit.dialog().locator("[name=email]").fill(email)
            visit.dialog().locator("button[type=submit]").click()
            expect(visit.dialog().locator("h2").first).to_have_text(f"{name} is ready")
            if name == "ci":
                key = visit.dialog().locator(".secret-passage").first
                key.locator("[data-do=reveal-part]").click()
                expect(key.locator("code")).to_contain_text("SLV_ESK_")
            page.keyboard.press("Escape")
            expect(page.locator(".env-card", has_text=name)).to_be_visible()
        log = subprocess.run(["git", "log", "--format=%s", "main"], cwd=repositories / "team.git", capture_output=True, text=True).stdout
        assert log.count("\n") >= 4, f"the repository doesn't know them: {log}"

        visit.go("vaults")
        page.locator("[data-do=new-vault]").first.click()
        visit.dialog().locator("[name=name]").fill("shop")
        visit.dialog().locator("[name=folder]").fill("deploy")
        choose(visit, "ci")
        visit.submit()
        file = home.work / "deploy/shop.slv.yaml"
        expect(page.locator(".reader")).to_have_count(2)

        page.locator("[data-do=vault-grant]").click()
        search = visit.dialog().locator("[name=reader]")
        search.fill(stranger)
        expect(visit.dialog().locator(".chip")).to_have_count(1)
        choose(visit, "prod")
        visit.submit()
        expect(page.locator(".reader")).to_have_count(4)

        page.locator("[data-do=vault-import]").click()
        visit.dialog().locator("textarea").fill("DATABASE_URL=postgres://db\nAPI_TOKEN='tok 81f2'\n")
        expect(visit.dialog().locator(".import-names li")).to_have_count(2)
        assert "tok 81f2" not in visit.dialog().locator(".split-preview").inner_text()
        visit.submit()
        visit.hears("Imported 2 secrets")
        drop(page, "more.env", "REGION=eu\nAPI_TOKEN=other\n")
        expect(visit.dialog().locator(".import-names .exists")).to_have_text(re.compile("API_TOKEN"))
        expect(visit.dialog().locator("[type=submit]")).to_have_text("Import 1 secret")
        visit.dialog().locator("label", has_text="Replace them").click()
        expect(visit.dialog().locator("[type=submit]")).to_have_text("Import 2 secrets")
        visit.dialog().locator("label", has_text="Keep their values").click()
        visit.submit()
        visit.hears("Imported 1 secret")
        values = json.loads(home.slv("vault", "get", "-v", "deploy/shop.slv.yaml", "--format", "json", SLV_ENV_SECRET_KEY=alice))
        assert values == {"API_TOKEN": "tok 81f2", "DATABASE_URL": "postgres://db", "REGION": "eu"}, values

        dialog = visit.menu("vault-export")
        expect(dialog.locator("[data-text]")).to_contain_text("••••••••")
        dialog.locator("label", has_text="YAML").click()
        dialog.locator("[data-show]").click()
        expect(dialog.locator("[data-text]")).to_contain_text("API_TOKEN: tok 81f2")
        page.keyboard.press("Escape")
        expect(page.locator("dialog")).to_have_count(0)

        (home.work / "config").mkdir()
        config = home.work / "config/app.yaml"
        config.write_text("port: 8080 # stays\nmail:\n  password: hunter2\n")
        dialog = visit.menu("vault-ref")
        pick(dialog, "config", "app.yaml")
        expect(dialog.locator("[data-text]")).to_contain_text("{{SLV.shop.mail__password}}")
        assert "hunter2" in config.read_text(), "the preview has changed the file"
        visit.submit()
        assert "hunter2" not in config.read_text() and "8080 # stays" in config.read_text(), config.read_text()
        dialog = visit.menu("vault-deref")
        pick(dialog, "config", "app.yaml")
        expect(dialog.locator("[data-text]")).to_contain_text("{{SLV.shop.mail__password}}")
        dialog.locator("[data-show]").click()
        expect(dialog.locator("[data-text]")).to_contain_text("hunter2")
        visit.submit()
        assert "hunter2" in config.read_text()

        dialog = visit.menu("vault-kubernetes")
        dialog.locator("textarea").fill("apiVersion: v1\nkind: Secret\nmetadata: {name: web, namespace: shop}\nstringData: {ADMIN: s3cret}\n")
        visit.submit()
        expect(page.locator("[data-facts]")).to_contain_text("namespace shop")
        dialog = visit.menu("vault-details")
        dialog.locator("[name=namespace]").fill("")
        visit.submit()
        expect(page.locator("[data-facts]")).not_to_contain_text("namespace")

        # Whoever loses their access can't open any version that comes after that.
        old_key = page.locator("[data-public-key]").inner_text()
        page.get_by_role("button", name="Take access away from ci", exact=True).click()
        visit.submit()
        expect(page.locator(".reader")).to_have_count(3)
        assert page.locator("[data-public-key]").inner_text() != old_key

        # Somebody else changes the file, and the page shows it by itself.
        home.slv("vault", "put", "-v", "deploy/shop.slv.yaml", "-n", "FROM_GIT", "--value", "x")
        expect(secret(page, "FROM_GIT")).to_be_visible(timeout=10_000)
        # If they do that at the same moment, nothing is lost, and nothing overwritten.
        page.locator(".add-name").fill("MINE")
        page.locator(".add-form textarea").fill("my value")
        home.slv("vault", "put", "-v", "deploy/shop.slv.yaml", "-n", "THEIRS", "--value", "x")
        page.locator(".add-form textarea").press("Enter")
        visit.hears("The file has changed in the meantime")
        expect(secret(page, "THEIRS")).to_be_visible()
        expect(page.locator(".add-form textarea")).to_have_value("my value")
        page.locator(".add-form textarea").press("Enter")
        expect(secret(page, "MINE")).to_be_visible()

        dialog = visit.menu("vault-rename")
        dialog.locator("[name=file]").fill("shop.prod.slv.yaml")
        visit.submit()
        expect(page.locator("h1")).to_have_text("shop.prod")
        assert not file.exists() and (home.work / "deploy/shop.prod.slv.yaml").exists()
        visit.menu("vault-delete")
        visit.submit()
        expect(page.locator("main[data-view=vaults]")).to_be_visible()
        assert not (home.work / "deploy/shop.prod.slv.yaml").exists()

        # Removing a profile takes a confirmation in the terminal, and an active one stays.
        visit.go("environments")
        page.locator(".env-card", has_text="bob").click()
        visit.dialog().locator("[data-do=root-environment]").click()
        visit.submit()
        visit.hears("bob is the root environment now")
        card = page.locator(".env-card strong", has_text=re.compile("^ci$"))
        card.click()
        visit.dialog().locator("[data-do=remove-environment]").click()
        visit.submit()
        expect(card).to_have_count(0)

        # From now on, only the team gets access, and its list only changes with a review.
        bare, clone = repositories / "team.git", home.base / "clone"
        gitserver.git("clone", "--quiet", str(bare), str(clone), cwd=home.base)
        (clone / "settings.yaml").write_text("accessOnlyForTeam: block\n")
        team_list = (clone / "environments.yaml").read_text()
        entry = f"environments:\n    {alice_key}: {{publicKey: {alice_key}, name: alice, type: user}}\n"
        (clone / "environments.yaml").write_text(team_list.replace("environments:\n", entry))
        gitserver.git("add", ".", cwd=clone)
        gitserver.git("commit", "--quiet", "-m", "Only let the team in", cwd=clone)
        gitserver.git("push", "--quiet", cwd=clone)
        gitserver.protect(bare)
        check_proposals(visit, bare)

        visit.go("vaults")
        page.locator("[data-do=new-vault]").first.click()
        visit.dialog().locator("[name=name]").fill("plans")
        chips = visit.dialog().locator(".chip")
        expect(chips).to_have_text(["alice", "bob"])
        visit.dialog().locator("[name=reader]").fill(stranger)
        expect(chips).to_have_count(3)
        choose(visit, "prod")
        visit.dialog().locator("button[type=submit]").click()
        refusal = "is not in the profile team, and only its environments get access"
        expect(visit.dialog()).to_contain_text(refusal)
        assert not (home.work / "plans.slv.yaml").exists()
        chips.nth(2).click()
        expect(chips).to_have_text(["alice", "bob", "prod"])
        visit.submit()
        expect(page.locator(".reader")).to_have_count(3)
        page.locator("[data-do=vault-grant]").click()
        visit.dialog().locator("[name=reader]").fill(stranger)
        expect(visit.dialog().locator(".chip")).to_have_count(1)
        visit.dialog().locator("button[type=submit]").click()
        expect(visit.dialog()).to_contain_text(refusal)
        page.keyboard.press("Escape")
        expect(page.locator("dialog")).to_have_count(0)
        expect(page.locator(".reader")).to_have_count(3)
    server.shutdown()


def check_proposals(visit: Visit, bare: pathlib.Path) -> None:
    """If the server only takes changes with a review, they can wait on a branch of their own."""
    page, title = visit.page, visit.page.locator("dialog.sheet:last-of-type h2").first

    def branches() -> list[str]:
        return gitserver.git("branch", "--format=%(refname:short)", cwd=bare).split()

    def listed(branch: str) -> str:
        return gitserver.git("show", f"{branch}:environments.yaml", cwd=bare)

    def check_link(place: Locator, branch: str) -> None:
        expect(place).to_contain_text(f"It is on the branch {branch}.")
        expect(place).to_contain_text("The profile stays as it is until somebody merges that into main.")
        link = place.get_by_role("link", name="Open the pull request")
        expect(link).to_have_attribute("href", f"https://git.example.com/our-team/profile/pull/new/{branch}")
        expect(link).to_have_attribute("target", "_blank")
        expect(link).to_be_focused()

    # Whoever says no is where they have been before, and nothing has changed.
    prod = page.locator(".env-card", has_text="prod")
    prod.click()
    visit.dialog().locator("[data-do=remove-environment]").click()
    visit.dialog().locator("button[type=submit]").click()
    expect(title).to_have_text("Put it on a branch?")
    expect(visit.dialog()).to_contain_text("Your team reviews changes to the profile team first.")
    page.keyboard.press("Escape")
    expect(title).to_have_text("Remove prod from team?")
    assert branches() == ["main"], branches()

    visit.dialog().locator("button[type=submit]").click()
    expect(title).to_have_text("Put it on a branch?")
    visit.dialog().locator("button[type=submit]").click()
    expect(title).to_have_text("Your change waits for a review")
    check_link(visit.dialog(), "slv/remove-prod")
    page.keyboard.press("Escape")
    expect(page.locator("dialog")).to_have_count(0)
    expect(prod).to_be_visible()
    assert "name: prod" in listed("main") and "name: prod" not in listed("slv/remove-prod")

    # The secret key of a new environment is only there once, so its dialog has to stay.
    page.locator("[data-do=new-environment]").click()
    visit.dialog().locator("[name=name]").fill("dana")
    visit.dialog().locator("button[type=submit]").click()
    expect(title).to_have_text("dana is ready")
    place = visit.dialog().locator(".passage", has_text="Not in your profile yet")
    expect(place).to_contain_text("Your team reviews changes to the profile team first.")
    place.get_by_role("button", name="Put it on a branch").click()
    check_link(visit.dialog().locator(".passage", has_text="Waiting for a review"), "slv/add-dana")
    visit.dialog().locator("[data-do=reveal-part][data-part=key]").click()
    expect(visit.dialog().locator(".secret-passage code").first).to_contain_text("SLV_ESK_")
    page.keyboard.press("Escape")
    expect(page.locator("dialog")).to_have_count(0)
    expect(page.locator(".env-card", has_text="dana")).to_have_count(0)
    assert "name: dana" in listed("slv/add-dana") and "name: prod" in listed("slv/add-dana")
    assert branches() == ["main", "slv/add-dana", "slv/remove-prod"], branches()

    # Any other reason comes from the server itself. Some don't take a branch either.
    gitserver.protect(bare, "refs/heads/*")
    prod.click()
    visit.dialog().locator("[data-do=edit-environment]").click()
    visit.dialog().locator("[name=email]").fill("team@example.com")
    visit.dialog().locator("button[type=submit]").click()
    expect(title).to_have_text("Put it on a branch?")
    visit.dialog().locator("button[type=submit]").click()
    expect(visit.dialog()).to_contain_text("The server has refused the branch slv/change-prod: ")
    expect(visit.dialog()).to_contain_text("Changes must be made through a pull request.")
    page.keyboard.press("Escape")
    expect(title).to_have_text("Change prod")
    expect(visit.dialog().locator("[name=email]")).to_have_value("team@example.com")
    visit.dialog().get_by_role("button", name="Cancel").click()
    expect(page.locator("dialog")).to_have_count(0)


def history(browser: Browser, home: Home) -> None:
    """Who has changed what, from the commits of several people, and old values that come back"""
    repositories = home.base / "git"
    repositories.mkdir()
    gitserver.make_repository(repositories)
    server = gitserver.serve(repositories)
    writer = ("--committer-name", "Alice", "--committer-email", "alice@example.com")
    home.slv("profile", "new", "git", "--name", "team", "--repo", f"http://127.0.0.1:{server.server_port}/team.git", *writer)
    keys = {name: home.new_environment(name, "--add") for name in ("alice", "bob")}
    (alice, alice_key), (bob, bob_key) = keys["alice"], keys["bob"]
    gitserver.git("init", "--quiet", "--initial-branch=main", cwd=home.work)

    def set_value(name: str, value: str, *options: str) -> None:
        home.slv("vault", "put", "-v", "shop.slv.yaml", "-n", name, "--value", value, "--force", *options)

    def commit(who: str, *message: str) -> str:
        gitserver.git("add", ".", cwd=home.work)
        gitserver.git("commit", "--quiet", *(part for text in message for part in ("-m", text)), cwd=home.work, who=who)
        return gitserver.git("rev-parse", "HEAD", cwd=home.work)

    home.slv("vault", "new", "-v", "shop.slv.yaml", "--ecc", "-k", alice, "-k", bob)
    for name, value in (("API_KEY", "first-key"), ("DATABASE_URL", "postgres://db")):
        set_value(name, value)
    set_value("LOG_LEVEL", "debug", "--plaintext")
    begin = commit("Alice", "Add a vault")
    set_value("API_KEY", "second-key")
    rotation = commit("Bob", "Rotate the API key", "The old one expires tomorrow.")
    home.slv("vault", "access", "rm", "-v", "shop.slv.yaml", "-k", bob, SLV_ENV_SECRET_KEY=alice_key)
    farewell = commit("Alice", "Bob has left the team")
    home.slv("vault", "rm", "-v", "shop.slv.yaml", "-n", "DATABASE_URL")
    removal = commit("Alice", "The database is gone")
    set_value("LOG_LEVEL", "info", "--plaintext")

    def value_of(name: str) -> str:
        return home.slv("vault", "get", "-v", "shop.slv.yaml", "-n", name, SLV_ENV_SECRET_KEY=alice_key).strip()

    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice_key}) as visit:
        page = visit.page

        def change(commit: str, name: str) -> Locator:
            return page.locator(f'.moment[data-key="{commit}"] .change[data-key$=" {name}"]')

        def people() -> list[str]:
            return page.locator(".moment-who strong").all_inner_texts()

        page.locator(".vault-card").first.click()
        expect(secret(page, "API_KEY").locator(".who")).to_contain_text("Bob")
        expect(secret(page, "LOG_LEVEL").locator(".who")).to_contain_text("not committed")
        page.locator("[data-do=vault-history]").click()
        expect(page.locator("h1")).to_have_text("History of shop")
        assert people() == ["Not committed yet", "Alice", "Alice", "Bob", "Alice"], people()
        expect(page.locator("[data-facts]")).to_contain_text("4 commits by 2 people")
        assert page.locator(f'.moment[data-key="{farewell}"] .change-what').all_inner_texts() == ["New key for the vault", "No more access for bob"]
        check_names(page, "history")

        # The whole message, an old value, and the same in the clipboard
        head = page.locator(f'.moment[data-key="{rotation}"] .moment-head')
        head.focus()
        page.keyboard.press("Enter")
        expect(page.locator(".moment-message:not([hidden])")).to_have_text("The old one expires tomorrow.")
        page.keyboard.press("c")
        visit.hears("Copied the ID of the commit")
        assert page.evaluate("copied") == rotation
        change(begin, "API_KEY").focus()
        page.keyboard.press("x")
        expect(change(begin, "API_KEY").locator("[data-value]")).to_have_text("first-key")
        page.keyboard.press("c")
        visit.hears("Copied the value of API_KEY")
        assert page.evaluate("copied") == "first-key"

        # Bob may still know the value that comes back.
        page.keyboard.press("b")
        expect(visit.dialog().locator("h2").first).to_have_text("Bring back API_KEY?")
        expect(visit.dialog()).to_contain_text("bob can’t read this vault any more")
        page.keyboard.press("Enter")
        visit.hears("API_KEY has its old value again")
        expect(change("now", "API_KEY")).to_contain_text("value of today")
        assert value_of("API_KEY") == "first-key"
        assert focused(page).startswith("Added API_KEY"), focused(page)

        # The value of today isn't in any commit. Enter alone doesn't throw it away.
        change(begin, "LOG_LEVEL").locator("[data-do=old-restore]").click()
        expect(visit.dialog()).to_contain_text("isn’t in any commit")
        page.keyboard.press("Enter")
        expect(page.locator("dialog")).to_have_count(0)
        assert value_of("LOG_LEVEL") == "info"
        change(removal, "DATABASE_URL").locator("[data-do=old-restore]").click()
        expect(visit.dialog()).to_contain_text("The vault gets DATABASE_URL again")
        visit.submit()
        expect(change("now", "DATABASE_URL")).to_contain_text(f"as in {begin[:7]}")
        assert value_of("DATABASE_URL") == "postgres://db"

        # Somebody commits all of that, and the page shows it by itself.
        latest = commit("Bob", "Go back")
        expect(page.locator(f'.moment[data-key="{latest}"]')).to_be_visible(timeout=10_000)
        expect(page.locator('.moment[data-key="now"]')).to_have_count(0)

        page.keyboard.press("f")
        page.keyboard.type("rotate")
        expect(page.locator(".moment")).to_have_count(1)
        page.keyboard.press("ArrowDown")
        assert focused(page).startswith("Bob, "), focused(page)
        page.keyboard.press("f")
        page.keyboard.type("nobody has written this")
        expect(page.locator(".grid-empty")).to_be_visible()
        page.keyboard.press("Escape")
        expect(page.locator(".moment")).to_have_count(5)

        # Only one secret, and from there to the vault and back
        change(begin, "API_KEY").focus()
        page.keyboard.press("h")
        expect(page.locator("h1")).to_have_text("History of API_KEY")
        assert page.locator(".change-what").all_inner_texts() == ["Changed", "Changed", "Added"]
        check_names(page, "history of one secret")
        page.keyboard.press("h")
        expect(page.locator("h1")).to_have_text("History of shop")
        for width in (360, 820, 1280, 1920):
            page.set_viewport_size({"width": width, "height": 800})
            check_width(page, f"history at {width}")

    # Whoever has lost access can still see everything from before that.
    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": bob_key}) as visit:
        page = visit.page
        page.locator(".vault-card").first.click()
        expect(page.locator("h1")).to_have_text("shop")
        page.keyboard.press("h")
        for commit_id, is_possible in ((latest, False), (rotation, True)):
            button = page.locator(f'.moment[data-key="{commit_id}"] .change[data-key$=" API_KEY"] .eye')
            expect(button).to_be_enabled(enabled=is_possible)
        expect(page.locator(f'.moment[data-key="{latest}"] .eye').first).to_have_attribute("title", re.compile("can’t open the vault as it was then"))
    server.shutdown()


def choose(visit: Visit, name: str) -> None:
    """Finds a reader by their name"""
    search = visit.dialog().locator("[name=reader]")
    search.fill(name)
    search.press("Enter")
    expect(visit.dialog().locator(".chip", has_text=name)).to_be_visible()


def pick(dialog: Locator, *path: str) -> None:
    for name in path:
        dialog.locator(".files-list li", has_text=name).click()


def drop(page: Page, name: str, content: str) -> None:
    """Drops a file onto the page"""
    transfer = page.evaluate_handle(
        "([name, content]) => { const all = new DataTransfer(); all.items.add(new File([content], name)); return all; }", [name, content]
    )
    for event in ("dragenter", "dragover", "drop"):
        page.dispatch_event(".vault-page", event, {"dataTransfer": transfer})


def endings(browser: Browser, home: Home) -> None:
    """A session ends in many ways, and the page always says why."""
    home.slv("vault", "new", "-v", "shop.slv.yaml", "--ecc", "-k", home.new_environment("ci")[0])

    def ends(visit: Visit, title: str, page: Page | None = None) -> None:
        expect((page or visit.page).locator("h1")).to_have_text(title)
        assert "shop" not in (page or visit.page).content(), "the page still knows a vault"

    with visiting(browser, home, enters=False) as visit:
        page, program = visit.page, visit.program
        page.goto(program.link())
        program.wait_for("A browser wants to connect")
        assert "shop" not in page.content(), "the page knows a vault before anybody has agreed"
        program.press("\x1b")
        ends(visit, "You have refused this page")

        old = program.new_link()
        visit.enter(old)
        page.reload()
        ends(visit, "The reload has ended the session")

        link = program.new_link()
        assert link != old
        page.goto("about:blank")
        page.goto(old)
        ends(visit, "This link doesn’t work any more")
        # An old link doesn't disturb anybody who has the new one.
        page.goto("about:blank")
        visit.enter(link)
        second = visit.new_page()
        second.goto(link)
        ends(visit, "Somebody has used this link twice")
        ends(visit, "Somebody has used this link twice", second)
        program.wait_for("because the link was used twice")

        page.goto("about:blank")
        visit.enter(program.new_link())
        program.press("n")
        ends(visit, "SLV is open somewhere else")
        page.goto("about:blank")
        visit.enter(program.link())
        page.locator(".session-pill").click()
        page.locator("[data-do=end]").click()
        ends(visit, "The session has ended")
        program.wait_for("You have ended the connection")
        page.goto("about:blank")
        page.goto(link.split("#")[0])
        ends(visit, "Open SLV from your terminal")

    with visiting(browser, home, "--timeout", "10s") as visit:
        expect(visit.page.locator(".idle-banner")).to_be_visible()
        time.sleep(2)
        visit.page.locator("[data-do=stay]").click()
        time.sleep(7)
        expect(visit.page.locator("main .page")).to_be_visible()
        expect(visit.page.locator("h1")).to_have_text("Locked", timeout=15_000)
        visit.program.wait_for("Nobody has used SLV for 10 seconds")
        visit.page.goto("about:blank")
        visit.enter(visit.program.new_link("Enter  open again"))


HOSTILE = "<img src=x onerror='window.hacked = 1'>"


def hostile(browser: Browser, home: Home) -> None:
    """Names come from anybody, and are never more than text."""
    public, alice = home.new_environment("alice")
    other, _ = home.new_environment("other")
    site = home.base / "site"
    site.mkdir()
    environments = {
        public: {"publicKey": public, "name": "alice", "type": "service"},
        other: {"publicKey": other, "name": HOSTILE, "email": "</script><script>window.hacked = 2</script>", "type": "service", "tags": [HOSTILE, "a\u202eb"]},
    }
    (site / "environments.yaml").write_text(json.dumps({"environments": environments}))
    handler = functools.partial(QuietHandler, directory=site)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    home.slv("profile", "new", "http", "--name", "team", "--url", f"http://127.0.0.1:{server.server_port}")
    server.shutdown()
    folder = home.work / "<b>bold"
    folder.mkdir()
    file = folder / "a\"b'<i>.slv.yaml"
    home.slv("vault", "new", "-v", "shop.slv.yaml", "--ecc", "-k", public)
    home.slv("vault", "new", "-v", str(file.relative_to(home.work)), "--ecc", "-k", public, "-k", other)
    home.slv("vault", "put", "-v", str(file.relative_to(home.work)), "-n", "NOTE", "--value", HOSTILE)
    home.slv("vault", "put", "-v", str(file.relative_to(home.work)), "-n", "PLAIN", "--value", HOSTILE, "--plaintext")
    text = file.read_text()
    file.write_text(text.replace("metadata:\n", f"metadata:\n    namespace: \"{HOSTILE}\"\n", 1))
    gitserver.git("init", "--quiet", cwd=home.work)
    gitserver.git("add", ".", cwd=home.work)
    gitserver.git("commit", "--quiet", "-m", HOSTILE, "-m", HOSTILE, cwd=home.work, who="Eve &lt;b&gt; Example")
    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice}) as visit:
        page = visit.page
        page.keyboard.press("t")
        expect(page.locator(".tree-row", has_text="<b>bold")).to_be_visible()
        page.locator(".tree-row", has_text="a\"b'<i>").click()
        expect(page.locator(".reader", has_text="<img")).to_be_visible()
        secret(page, "NOTE").locator(".eye").click()
        expect(secret(page, "NOTE").locator("[data-value]")).to_have_text(HOSTILE)
        expect(secret(page, "PLAIN").locator("[data-value]")).to_have_text(HOSTILE)
        expect(secret(page, "PLAIN").locator(".who strong")).to_have_text("Eve &lt;b&gt; Example")
        page.locator("[data-do=vault-history]").click()
        expect(page.locator(".moment-title")).to_have_text(HOSTILE)
        page.locator("[data-do=history-message]").click()
        expect(page.locator(".moment-message")).to_have_text(HOSTILE)
        assert page.locator("main img").count() == 0
        visit.go("environments")
        page.locator(".env-card", has_text="<img").click()
        expect(visit.dialog().locator("h2").first).to_have_text(HOSTILE)
        page.keyboard.press("Escape")
        expect(page.locator("dialog")).to_have_count(0)
        page.keyboard.press("/")
        page.keyboard.type("img")
        expect(page.locator(".palette-results strong", has_text="<img").first).to_be_visible()
        page.keyboard.press("Escape")
        assert page.evaluate("window.hacked") is None, "a name has run as a program"
        assert page.locator("img, script[src='x'], main b, main i:not(.demo i)").count() == 0
    server.server_close()


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_: object) -> None:
        pass


def keyboard(browser: Browser, home: Home) -> None:
    """Everything is possible without a mouse, and every part has a name for those who can't see it."""
    public, alice = home.new_environment("alice")
    for name in ("shop", "deploy/shop.prod"):
        home.slv("vault", "new", "-v", f"{name}.slv.yaml", "--ecc", "-k", public)
    home.slv("vault", "put", "-v", "shop.slv.yaml", "-n", "API_KEY", "--value", "pay-4fQ2m9LkVx7T")
    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice}) as visit:
        page = visit.page
        page.keyboard.press("/")
        page.keyboard.type("api")
        expect(page.locator(".palette [aria-selected=true]")).to_contain_text("API_KEY")
        page.keyboard.press("Enter")
        expect(page.locator("h1")).to_have_text("shop")
        page.keyboard.press("a")
        page.keyboard.type("NEW_KEY")
        page.keyboard.press("Tab")
        page.keyboard.type("a value?/")
        page.keyboard.press("Enter")
        expect(secret(page, "NEW_KEY")).to_be_visible()
        page.locator("h1").click()
        page.keyboard.press("?")
        panel = page.locator(".guide-panel")
        expect(panel.locator("h2")).to_have_text("Secrets on the page")
        panel.locator(".guide-topics button").nth(1).click()
        expect(panel.locator("h2")).to_have_text("Add and change secrets")
        # It is still open after somebody has read more in the whole guide, and also in the next session.
        panel.locator("[data-do=guide-open]").click()
        expect(page.locator("main[data-view=guide] h2").first).to_have_text("Vaults")
        expect(panel).to_have_count(0)
        page.go_back()
        expect(panel).to_be_visible()
        page.locator("[data-do=theme]").click()
        assert page.evaluate("document.documentElement.dataset.theme") == "dark"
        page.reload()
        link = visit.program.new_link()
        assert link.endswith(".dark"), link
        page.goto("about:blank")
        visit.enter(link)
        assert page.evaluate("document.documentElement.dataset.theme") == "dark"
        expect(panel).to_be_visible()
        page.locator(".vault-card", has_text="shop.slv.yaml").click()
        expect(page.locator("h1")).to_have_text("shop")
        page.keyboard.press("?")
        expect(panel).to_have_count(0)
        page.keyboard.press("n")
        expect(page.locator("dialog")).to_have_count(0)
        page.go_back()
        expect(page.locator("main[data-view=vaults]")).to_be_visible()
        page.keyboard.press("n")
        expect(visit.dialog().locator("h2").first).to_have_text("New vault")
        page.keyboard.press("Escape")
        page.go_forward()
        expect(page.locator("h1")).to_have_text("shop")
        # The browser must not load the page again, because that ends the session.
        page.evaluate("addEventListener('keydown', (event) => { window.stopped = event.defaultPrevented; })")
        for key in ("F5", "Control+r", "Meta+r"):
            page.evaluate("window.stopped = undefined")
            page.keyboard.press(key)
            assert page.evaluate("window.stopped"), f"{key} loads the page again"
        for view in ("vaults", "environments", "profiles", "guide"):
            visit.go(view)
            check_names(page, view)
        page.locator(".session-pill").click()
        check_names(page, "session")
        page.locator("[data-do=system]").click()
        expect(page.locator("main[data-view=system]")).to_be_visible()
        check_names(page, "system")
        page.locator("[data-do=reset]").click()
        visit.program.wait_for("Delete everything that SLV keeps on this computer?")
        visit.program.press("\x1b")
        expect(page.locator(".terminal-wait")).to_have_count(0)


def check_guide_names(page: Page, home: Home) -> None:
    """The guide in the release of a fork has to lead to the fork."""
    release = re.search(r"https://github\.com/([^/\s]+/[^/\s]+)/releases/", home.slv("version"))
    repository = release[1] if release else "amagioss/slv"
    page.locator(".guide-nav button", has_text="Get started").click()
    expect(page.locator(".guide-article h2").first).to_have_text("Get started")
    # Some of them are in tabs that nobody has opened yet, or behind links.
    text = page.locator(".guide-article").evaluate("part => part.innerHTML")
    for name in (f"https://github.com/{repository}/releases", f"ghcr.io/{repository.lower()}", "/scripts/install.sh"):
        assert name in text, f"the guide of {repository} doesn't name {name}"
    assert repository == "amagioss/slv" or "amagioss" not in text, f"the guide of {repository} leads to the original"


def focused(page: Page) -> str:
    """What the keys belong to"""
    return page.evaluate("(({ activeElement: it }) => it.dataset.path || it.ariaLabel || it.name || it.textContent.trim())(document)")


def folders(browser: Browser, home: Home) -> None:
    """The folders at the side lead from each vault to all others, and never mix them up."""
    public, alice = home.new_environment("alice")
    other, _ = home.new_environment("other")
    for name in ("shop", "apps/web/deploy/web", "deploy/shop.prod", "deploy/shop.staging", "deploy/eu/shop.prod", "large"):
        home.slv("vault", "new", "-v", f"{name}.slv.yaml", "--ecc", "-k", public)
        home.slv("vault", "put", "-v", f"{name}.slv.yaml", "-n", "WHERE", "--value", name)
    home.slv("vault", "new", "-v", "old/closed.slv.yaml", "--ecc", "-k", other)
    (home.work / "old/broken.slv.yaml").write_text("SLV: nothing\n")
    many = home.base / "many.json"
    many.write_text(json.dumps({f"NAME_{number}": "x" * 40 for number in range(4000)}))
    home.slv("vault", "put", "-v", "large.slv.yaml", "--file", str(many))
    wide = {"width": 1440, "height": 900}
    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice}, viewport=wide, reduced_motion="no-preference") as visit:
        page = visit.page

        def row(key: str) -> Locator:
            return page.locator(f'.tree-row[data-key="{key}"]')

        def is_at(path: str) -> None:
            expect(page.locator("[data-facts] code")).to_have_text(path)
            expect(page.locator(".tree-row[aria-current]")).to_have_attribute("data-key", path)

        assert page.locator(".tree-name").all_inner_texts() == [
            "All vaults", "apps/web/deploy", "web", "deploy", "eu", "shop.prod", "shop.prod", "shop.staging", "old", "broken", "closed", "large", "shop",
        ]
        row("deploy/shop.prod.slv.yaml").click()
        is_at("deploy/shop.prod.slv.yaml")
        row("deploy/eu/shop.prod.slv.yaml").click()
        is_at("deploy/eu/shop.prod.slv.yaml")
        secret(page, "WHERE").locator(".eye").click()
        expect(secret(page, "WHERE").locator("[data-value]")).to_have_text("deploy/eu/shop.prod")

        # Every click counts, however soon it comes after another one.
        for pause in (30, 150, 300):
            for key in ("shop.slv.yaml", "deploy/shop.prod.slv.yaml"):
                spot = row(key).bounding_box()
                page.mouse.click(spot["x"] + 80, spot["y"] + 12)
                page.wait_for_timeout(pause)
            is_at("deploy/shop.prod.slv.yaml")
            page.wait_for_timeout(500)

        # The answer for the large one comes last, when somebody has gone on already. It must not change anything any more.
        page.evaluate("for (const key of ['large.slv.yaml', 'deploy/shop.staging.slv.yaml']) document.querySelector(`.tree-row[data-key=\"${key}\"]`).click()")
        is_at("deploy/shop.staging.slv.yaml")
        time.sleep(2)
        put(page, "ADDED", "value")
        # With a colon, because among so many encrypted letters, every short word is somewhere by chance.
        assert "ADDED:" in (home.work / "deploy/shop.staging.slv.yaml").read_text(), "the secret isn't in the vault on the page"
        assert "ADDED:" not in (home.work / "large.slv.yaml").read_text(), "the secret is in another vault"

        # A folder shows what is in it, and a new vault goes there.
        row("deploy/").click()
        expect(page.locator("h1")).to_have_text("deploy")
        expect(page.locator(".vault-card")).to_have_count(3)
        page.locator("[data-do=new-vault]").click()
        expect(visit.dialog().locator("[name=folder]")).to_have_value("deploy")
        visit.dialog().locator("[name=name]").fill("shop.dev")
        visit.submit()
        is_at("deploy/shop.dev.slv.yaml")
        row("deploy/").locator(".tree-mark").click()
        expect(row("deploy/shop.dev.slv.yaml")).to_have_count(0)
        expect(page.locator("h1")).to_have_text("shop.dev")
        page.locator(".way-up .back").first.click()
        expect(page.locator("h1")).to_have_text("Vaults")
        page.keyboard.press("f")
        page.keyboard.type("eu/")
        expect(page.locator(".vault-card")).to_have_count(1)
        page.keyboard.press("ArrowDown")
        assert focused(page) == "deploy/eu/shop.prod.slv.yaml"
        page.keyboard.press("f")
        page.keyboard.press("Escape")
        expect(page.locator(".vault-card")).to_have_count(9)
        # Whatever is open is in sight again.
        page.locator('.vault-card[data-path="deploy/shop.dev.slv.yaml"]').click()
        is_at("deploy/shop.dev.slv.yaml")
        # The file gets another name, and what somebody is typing stays.
        page.locator(".add-form textarea").fill("half a value")
        visit.menu("vault-rename").locator("[name=file]").fill("shop.test.slv.yaml")
        visit.submit()
        is_at("deploy/shop.test.slv.yaml")
        expect(page.locator(".add-form textarea")).to_have_value("half a value")
        page.locator(".add-form textarea").fill("")
        # Others add a vault, while this one is open.
        home.slv("vault", "new", "-v", "old/found.slv.yaml", "--ecc", "-k", other)
        expect(row("old/found.slv.yaml")).to_be_visible(timeout=20_000)
        row("old/broken.slv.yaml").click()
        expect(page.locator(".vault-card.broken")).to_contain_text("SLV can’t read this file")

        # Without enough room, the folders come when somebody wants them.
        page.set_viewport_size({"width": 900, "height": 800})
        expect(page.locator(".tree")).to_be_hidden()
        page.locator("[data-do=tree-show]").click()
        row("shop.slv.yaml").click()
        expect(page.locator("h1")).to_have_text("shop")
        expect(page.locator(".tree")).to_be_hidden()
        page.set_viewport_size(wide)
        expect(page.locator(".tree")).to_be_visible()
        # Whoever doesn't want them at the side doesn't have to say so again.
        page.locator("[data-do=tree-hide]").click()
        expect(page.locator(".tree")).to_be_hidden()
        page.goto("about:blank")
        visit.enter(visit.program.new_link())
        expect(page.locator("[data-do=tree-show]")).to_be_visible()
        expect(page.locator(".tree")).to_be_hidden()
        page.keyboard.press("t")
        expect(page.locator(".tree")).to_be_visible()


def keys(browser: Browser, home: Home) -> None:
    """A list is one stop for Tab, and in it, the keys are those of the terminal interface."""
    public, alice = home.new_environment("alice")
    other, _ = home.new_environment("other")
    for name in ("billing", "shop", "deploy/shop.prod"):
        home.slv("vault", "new", "-v", f"{name}.slv.yaml", "--ecc", "-k", public, "-k", other)
    for name in ("FIRST", "SECOND", "THIRD"):
        home.slv("vault", "put", "-v", "shop.slv.yaml", "-n", name, "--value", f"value of {name}")
    with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice}) as visit:
        page = visit.page

        def press(*names: str) -> None:
            for name in names:
                page.keyboard.press(name)

        press("ArrowDown")
        assert focused(page) == "billing.slv.yaml"
        press("ArrowRight", "Enter")
        expect(page.locator("h1")).to_have_text("shop")
        press("ArrowDown", "j")
        assert focused(page) == "SECOND"
        expect(page.locator(".hints")).to_contain_text("Show")
        value = secret(page, "SECOND").locator("[data-value]")
        press("x")
        expect(value).to_have_text("value of SECOND")
        press("Enter")
        expect(value).to_contain_text("SLV_VSS_")
        press("c")
        visit.hears("Copied SECOND")
        assert page.evaluate("copied") == "value of SECOND"
        press("e")
        page.keyboard.type("another value")
        press("Enter")
        visit.hears("Replaced SECOND")
        assert focused(page) == "SECOND"
        press("e", "Escape")
        assert focused(page) == "SECOND"
        # Enter alone removes nothing. After that, the next one is chosen.
        press("d")
        expect(visit.dialog().locator("h2").first).to_have_text("Remove SECOND?")
        press("Enter")
        expect(page.locator("dialog")).to_have_count(0)
        assert focused(page) == "SECOND"
        press("d", "ArrowRight", "Enter")
        expect(secret(page, "SECOND")).to_have_count(0)
        expect(page.locator("dialog")).to_have_count(0)
        assert focused(page) == "THIRD"
        press("k", "ArrowRight")
        assert focused(page) == "Show FIRST"
        press("ArrowLeft", "Tab")
        assert not page.evaluate("document.activeElement.closest('.secret-list')"), "Tab stays in the list"
        press("Shift+Tab")
        assert focused(page) == "FIRST"

        # In a field, every letter is only a letter.
        press("a")
        page.keyboard.type("xcedmnrt1?/")
        expect(page.locator(".add-name")).to_have_value("xcedmnrt1?/")
        press("Escape")
        assert focused(page) == "FIRST"
        press("m", "ArrowDown")
        assert focused(page).startswith("Move values out of a file")
        press("Escape")
        assert focused(page) == "More actions"
        page.locator(".reader").nth(1).focus()
        press("d")
        expect(visit.dialog().locator("h2").first).to_contain_text("Take access away from")
        press("Escape")

        # Typing in the search changes the list, but the dialog stays where it is.
        page.locator("[data-do=vault-grant]").click()
        expect(visit.dialog().locator("[name=reader]")).to_be_focused()
        page.wait_for_timeout(100)
        top = visit.dialog().bounding_box()["y"]
        visit.dialog().locator("[name=reader]").fill("nobody has this name")
        expect(visit.dialog().locator(".picker-empty")).to_be_visible()
        assert visit.dialog().bounding_box()["y"] == top, "the dialog has moved"
        press("Escape", "Escape")
        expect(page.locator("dialog")).to_have_count(0)

        # Nothing that somebody has typed is gone without a question.
        page.locator(".add-name").fill("TOKEN")
        page.locator(".add-form textarea").fill("not added yet")
        page.locator(".top nav [data-view=environments]").click()
        expect(visit.dialog().locator("h2").first).to_have_text("Leave without saving?")
        press("Enter")
        expect(page.locator("dialog")).to_have_count(0)
        expect(page.locator(".add-form textarea")).to_have_value("not added yet")
        page.go_back()
        expect(visit.dialog()).to_contain_text("TOKEN")
        visit.submit()
        expect(page.locator("main[data-view=vaults]")).to_be_visible()
        press("n", "n")
        expect(visit.dialog().locator("[name=name]")).to_be_focused()
        page.keyboard.type("half a name")
        press("Escape")
        expect(visit.dialog().locator(".sheet-problem")).to_contain_text("Press Esc once more")
        press("Escape")
        expect(page.locator("dialog")).to_have_count(0)

        # Back from a vault, somebody goes on at the same place.
        page.locator('.vault-card[data-path="shop.slv.yaml"]').click()
        expect(page.locator("h1")).to_have_text("shop")
        press("Escape")
        expect(page.locator("main[data-view=vaults]")).to_be_visible()
        page.wait_for_timeout(50)
        assert focused(page) == "shop.slv.yaml"
        press("t")
        expect(page.locator(".tree")).to_be_visible()
        press("ArrowDown", "ArrowLeft")
        expect(page.locator('.tree-row[data-key="deploy/"]')).to_have_attribute("aria-expanded", "false")
        press("ArrowRight", "ArrowRight", "Enter")
        expect(page.locator("h1")).to_have_text("shop.prod")
        for key, view in (("2", "environments"), ("3", "profiles"), ("4", "guide"), ("1", "vaults"), ("4", "guide")):
            press(key)
            expect(page.locator(f"main[data-view={view}]")).to_be_visible()
        title = page.locator(".guide-article h2").first
        first = title.inner_text()
        press("ArrowRight")
        expect(title).not_to_have_text(first)
        press("ArrowLeft")
        expect(title).to_have_text(first)
        press("Escape")
        expect(page.locator("main[data-view=vaults]")).to_be_visible()
        press("4")
        check_guide_names(page, home)


def check_names(page: Page, view: str) -> None:
    """Buttons and fields say what they are, and no id is there twice."""
    nameless = page.evaluate(
        """() => {
          const named = (element) => element.ariaLabel || element.textContent.trim() || element.title || element.labels?.length;
          const parts = [...document.querySelectorAll('button, input:not([type=hidden]), textarea, select, summary, [data-item]')];
          const ids = [...document.querySelectorAll('[id]')].map(({ id }) => id);
          return [...parts.filter((part) => !named(part)).map((part) => part.outerHTML.slice(0, 160)), ...ids.filter((id, index) => ids.indexOf(id) !== index)];
        }"""
    )
    assert not nameless, f"{view}: {nameless}"


def sizes(browser: Browser, home: Home) -> None:
    """Fits on every screen, in the light and in the dark, and the browser understands all styles."""
    public, alice = home.new_environment("alice")
    home.slv("vault", "new", "-v", "shop.slv.yaml", "--ecc", "-k", public)
    home.slv("vault", "new", "-v", "a/folder/with-a-name-that-nobody-wants-to-read-completely/shop.slv.yaml", "--ecc", "-k", public)
    for name in ("DATABASE_URL", "A_NAME_THAT_IS_MUCH_LONGER_THAN_ANYBODY_WOULD_WANT_TO_READ"):
        home.slv("vault", "put", "-v", "shop.slv.yaml", "-n", name, "--value", "x" * 300)
    for scheme, width in (("light", 360), ("dark", 820), ("light", 1280), ("dark", 1920)):
        settings = {"viewport": {"width": width, "height": 800}, "color_scheme": scheme}
        with visiting(browser, home, more={"SLV_ENV_SECRET_KEY": alice}, **settings) as visit:
            page = visit.page
            page.keyboard.press("t")
            expect(page.locator(".tree")).to_be_visible()
            check_width(page, f"folders at {width}")
            page.keyboard.press("Escape")
            page.locator(".vault-card").first.click()
            expect(secret(page, "DATABASE_URL")).to_be_visible()
            check_width(page, f"vault at {width}")
            secret(page, "DATABASE_URL").locator(".eye").click()
            expect(secret(page, "DATABASE_URL")).to_have_class(re.compile("shown"))
            check_width(page, f"long value at {width}")
            for action in ("vault-grant", "vault-import", "vault-run"):
                page.locator(f"main [data-do={action}]").first.click()
                expect(visit.dialog()).to_be_visible()
                check_width(page, f"{action} at {width}")
                page.keyboard.press("Escape")
                expect(page.locator("dialog")).to_have_count(0)
            page.locator("[data-do=help]").click()
            check_width(page, f"guide next to the vault at {width}")
            page.locator("[data-do=guide-close]").click()
            for view in ("vaults", "environments", "profiles", "guide"):
                visit.go(view)
                check_width(page, f"{view} at {width}")
            if width == 1280 and browser.browser_type.name == "chromium":
                unknown = page.evaluate(STYLES)
                assert unknown == [], f"the browser doesn't understand {unknown}"


# One wrong word, and the browser leaves out the whole rule without a message.
STYLES = """async () => {
  const text = (await (await fetch('/app.css')).text()).replace(/@font-face\\{[^}]*\\}/g, '').replace('navigation:auto', '');
  const rules = [...text.matchAll(/[;{]([a-z][a-z-]*):([^;{}]+)/g)].map(([, name, value]) => [name, value.replace(/!important$/, '')]);
  return [...new Set(rules.filter(([name, value]) => !CSS.supports(name, value)).map((rule) => rule.join(': ')))];
}"""


def check_width(page: Page, what: str) -> None:
    wide, own = page.evaluate("() => [document.documentElement.scrollWidth, innerWidth]")
    assert wide <= own, f"{what}: {wide} pixels, but there are only {own}"


TESTS: list[Callable[[Browser, Home], None]] = [newcomer, team, history, folders, endings, hostile, keyboard, keys, sizes]


def main() -> int:
    if not BIN.exists():
        print(f"missing slv binary: {BIN}", file=sys.stderr)
        return 1
    wanted = sys.argv[2:]
    known = {test.__name__: test for test in TESTS}
    if unknown := set(wanted) - set(KINDS) - set(known):
        print(f"there is no {', '.join(sorted(unknown))}", file=sys.stderr)
        return 1
    kinds = [kind for kind in KINDS if kind in wanted] or KINDS
    names = [name for name in known if name in wanted] or list(known)
    failed = 0
    with sync_playwright() as playwright:
        for kind in kinds:
            path = os.environ.get(f"SLV_TEST_{kind.upper()}")
            browser = getattr(playwright, kind).launch(executable_path=path)
            for name in names:
                begin = time.time()
                with tempfile.TemporaryDirectory(prefix="slv-web-") as folder:
                    try:
                        known[name](browser, Home(pathlib.Path(folder).resolve()))
                        print(f"{kind}: {name} ok, {time.time() - begin:.1f} s", flush=True)
                    except Exception as error:  # noqa: BLE001
                        failed += 1
                        where = [step.lineno for step in traceback.extract_tb(error.__traceback__) if step.filename == __file__]
                        print(f"{kind}: {name} FAILED in line {where[-1]}, from {where[1:-1]}\n{error}", file=sys.stderr, flush=True)
            browser.close()
    print("slv web: ok" if not failed else f"slv web: {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
