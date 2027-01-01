//! Attacks the server with real connections, and uses what the page can do.

use crate::api;
use crate::channel::{Channel, page::Page};
use crate::page;
use crate::server;
use crate::shared::{End, Shared};
use crate::terminal::{Handle, Message as ToTerminal, Question};
use futures_util::{SinkExt, StreamExt};
use hyper::body::Bytes;
use serde_json::{Value, json};
use slv_core::crypto::{KeyType, PublicKey, SecretKey};
use slv_core::environments::{Environment, SERVICE};
use slv_core::vaults::Vault;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

const SOON: Duration = Duration::from_secs(5);
const NOTHING_HAPPENS: Duration = Duration::from_millis(300);

struct Slv {
    shared: Arc<Shared>,
    terminal: Receiver<ToTerminal>,
}

fn start_with(idle: Duration) -> Slv {
    let listener = server::listen(Some(0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (handle, terminal) = Handle::new();
    // Other tests write vaults into the temporary folder, and the page would hear of them.
    let folder = "/does/not/exist".into();
    let shared = Shared::new(folder, port, idle, handle);
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    tokio::spawn(server::serve(listener, Arc::clone(&shared)));
    Slv { shared, terminal }
}

fn start() -> Slv {
    start_with(Duration::from_secs(60))
}

/// What a browser would send, except for what is given.
fn upgrade(host: &str, more: &str) -> String {
    format!(
        "GET /session HTTP/1.1\r\nHost: {host}\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{more}\r\n"
    )
}

impl Slv {
    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.shared.port)
    }

    /// Sends a request as it is, and returns the first part of the answer.
    async fn ask(&self, request: &str) -> (TcpStream, String) {
        let mut stream = TcpStream::connect(self.host()).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        while !answer.windows(4).any(|end| end == b"\r\n\r\n") {
            let byte = timeout(SOON, stream.read_u8()).await.unwrap();
            let Ok(byte) = byte else { break };
            answer.push(byte);
        }
        (stream, String::from_utf8(answer).unwrap())
    }

    async fn get(&self, path: &str) -> String {
        let host = self.host();
        self.ask(&format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"))
            .await
            .1
    }

    async fn socket(&self) -> WebSocketStream<TcpStream> {
        let host = self.host();
        let more = format!("Origin: http://{host}\r\nSec-Fetch-Site: same-origin\r\n");
        let (stream, answer) = self.ask(&upgrade(&host, &more)).await;
        assert!(answer.starts_with("HTTP/1.1 101"), "{answer}");
        assert!(answer.contains("sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        WebSocketStream::from_raw_socket(stream, Role::Client, None).await
    }

    /// Comes with a link, up to the moment when the user has to agree.
    async fn enter(&self, link: &str) -> Result<Visit, u16> {
        let mut socket = self.socket().await;
        let mut page = Page::new(link.split_once('#').unwrap().1);
        socket
            .send(Message::Binary(page.first().into()))
            .await
            .unwrap();
        let answer = match next(&mut socket).await {
            Message::Binary(answer) => answer,
            Message::Close(frame) => return Err(frame.unwrap().code.into()),
            other => panic!("{other:?}"),
        };
        let (channel, greeting, id) = page.finish(&answer).unwrap();
        let greeting: Value = serde_json::from_slice(&greeting).unwrap();
        assert_eq!(greeting, json!({ "version": slv_core::config::VERSION }));
        Ok(Visit {
            socket,
            channel,
            id,
        })
    }

    /// The question about a browser, which is the next thing in the terminal.
    fn visitor(&self) -> (String, oneshot::Sender<bool>) {
        match self.terminal.recv_timeout(SOON).unwrap() {
            ToTerminal::Visitor(visitor, answer) => (visitor.session_id, answer),
            _ => panic!("something else is in the terminal"),
        }
    }

    async fn connect(&self) -> Visit {
        let mut visit = self.enter(&self.shared.new_link()).await.unwrap();
        let (id, answer) = self.visitor();
        assert_eq!(id, visit.id);
        answer.send(true).unwrap();
        assert_eq!(visit.read().await, Ok(json!({ "event": "welcome" })));
        visit
    }

    fn has_ended(&self, reason: End) -> bool {
        let messages = std::iter::from_fn(|| self.terminal.recv_timeout(SOON).ok());
        messages
            .into_iter()
            .any(|m| matches!(m, ToTerminal::Ended(other) if other == reason))
    }
}

async fn next(socket: &mut WebSocketStream<TcpStream>) -> Message {
    timeout(SOON, socket.next())
        .await
        .expect("an answer")
        .unwrap()
        .unwrap()
}

struct Visit {
    socket: WebSocketStream<TcpStream>,
    channel: Channel,
    id: String,
}

impl Visit {
    /// The next message, or the code of the end.
    async fn read(&mut self) -> Result<Value, u16> {
        loop {
            match next(&mut self.socket).await {
                Message::Binary(frame) => {
                    if let Some(message) = self.channel.open(&frame).unwrap() {
                        return Ok(serde_json::from_slice(&message).unwrap());
                    }
                }
                Message::Close(frame) => return Err(frame.unwrap().code.into()),
                _ => {}
            }
        }
    }

    async fn send(&mut self, frame: Vec<u8>) {
        self.socket
            .send(Message::Binary(Bytes::from(frame)))
            .await
            .unwrap();
    }

    async fn ask(&mut self, action: &str) -> Result<Value, u16> {
        let request = json!({ "id": 7, "action": action }).to_string();
        for frame in self.channel.seal(request.as_bytes()) {
            self.send(frame).await;
        }
        self.read().await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_is_public_but_nobody_else_can_use_it() {
    let slv = start();
    let page = slv.get("/").await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    for header in [
        "content-security-policy: default-src 'none'; script-src 'self'; style-src 'self';",
        "frame-ancestors 'none'",
        "require-trusted-types-for 'script'",
        "x-frame-options: DENY",
        "cache-control: no-store",
        "cross-origin-resource-policy: same-origin",
        "cross-origin-opener-policy: same-origin",
        "referrer-policy: no-referrer",
        "x-content-type-options: nosniff",
        "content-type: text/html; charset=utf-8",
    ] {
        assert!(page.contains(header), "{header} is missing:\n{page}");
    }
    assert!(!page.to_lowercase().contains("access-control-allow"));
    assert!(!page.to_lowercase().contains("set-cookie"));
    for path in [
        "/guide.json",
        "/etc/passwd",
        "/../Cargo.toml",
        "/%2e%2e/x",
        "//",
        "/index.html/",
    ] {
        assert!(slv.get(path).await.starts_with("HTTP/1.1 404"), "{path}");
    }
    let host = slv.host();
    for (request, status) in [
        (
            format!("POST / HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n\r\n"),
            405,
        ),
        // Another website that has pointed its own name to this computer
        (
            "GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n".to_string(),
            421,
        ),
        (
            format!("GET / HTTP/1.1\r\nHost: {host}.evil.example\r\n\r\n"),
            421,
        ),
        ("GET / HTTP/1.1\r\n\r\n".to_string(), 421),
    ] {
        let answer = slv.ask(&request).await.1;
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}")),
            "{request}{answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_own_page_can_connect() {
    let slv = start();
    let host = slv.host();
    let own = format!("Origin: http://{host}\r\n");
    for (more, status) in [
        (String::new(), 403),
        ("Origin: null\r\n".to_string(), 403),
        ("Origin: https://evil.example\r\n".to_string(), 403),
        (format!("Origin: https://{host}\r\n"), 403),
        ("Origin: http://127.0.0.1:1\r\n".to_string(), 403),
        (format!("{own}Sec-Fetch-Site: cross-site\r\n"), 403),
        (format!("{own}Sec-Fetch-Site: same-site\r\n"), 403),
        (own.clone(), 101),
        (format!("{own}Sec-Fetch-Site: same-origin\r\n"), 101),
    ] {
        let answer = slv.ask(&upgrade(&host, &more)).await.1;
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}")),
            "{more}{answer}"
        );
    }
    // A name that leads to this computer is of no use either, even if everything fits together.
    let foreign = upgrade("evil.example:80", "Origin: http://evil.example:80\r\n");
    assert!(slv.ask(&foreign).await.1.starts_with("HTTP/1.1 421"));
    // Somebody who forwards a port has another number.
    let forwarded = upgrade("localhost:8080", "Origin: http://localhost:8080\r\n");
    assert!(slv.ask(&forwarded).await.1.starts_with("HTTP/1.1 101"));
    let request = format!("GET /session HTTP/1.1\r\nHost: {host}\r\n{own}\r\n");
    assert!(slv.ask(&request).await.1.starts_with("HTTP/1.1 426"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_gets_in_without_the_link() {
    let slv = start();
    let wrong = format!("http://x/#{}", "A".repeat(43));
    assert_eq!(slv.enter(&wrong).await.err(), Some(End::Unknown.code()));
    let link = slv.shared.new_link();
    assert_eq!(slv.enter(&wrong).await.err(), Some(End::Unknown.code()));
    for garbage in [vec![], vec![0; 10], vec![7; 48], vec![7; 60_000]] {
        let mut socket = slv.socket().await;
        socket.send(Message::Binary(garbage.into())).await.unwrap();
        assert!(matches!(next(&mut socket).await, Message::Close(_)));
    }
    let mut socket = slv.socket().await;
    socket.send(Message::text("hello")).await.unwrap();
    assert!(matches!(next(&mut socket).await, Message::Close(_)));
    // None of them is worth a word in the terminal, and the link still works.
    assert!(slv.terminal.recv_timeout(NOTHING_HAPPENS).is_err());
    assert!(slv.enter(&link).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_comes_out_before_the_user_agrees() {
    let slv = start();
    let mut visit = slv.enter(&slv.shared.new_link()).await.unwrap();
    let (_, answer) = slv.visitor();
    assert!(timeout(NOTHING_HAPPENS, visit.socket.next()).await.is_err());
    // Whoever asks before that is no page of SLV.
    assert_eq!(visit.ask("state").await, Err(End::Unreadable.code()));
    assert!(answer.is_closed(), "the question goes away");

    let link = slv.shared.new_link();
    let mut visit = slv.enter(&link).await.unwrap();
    loop {
        if let ToTerminal::Visitor(_, answer) = slv.terminal.recv_timeout(SOON).unwrap() {
            answer.send(false).unwrap();
            break;
        }
    }
    assert_eq!(visit.read().await, Err(End::Declined.code()));
    assert!(slv.has_ended(End::Declined));
    assert_eq!(
        slv.enter(&link).await.err(),
        Some(End::Unknown.code()),
        "it is worthless"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_is_used_twice_ends_everything() {
    let slv = start();
    let link = slv.shared.new_link();
    let mut first = slv.enter(&link).await.unwrap();
    let (_, answer) = slv.visitor();
    assert_eq!(
        slv.enter(&link).await.err(),
        Some(End::LinkUsedTwice.code())
    );
    assert_eq!(first.read().await, Err(End::LinkUsedTwice.code()));
    assert!(answer.is_closed() && slv.has_ended(End::LinkUsedTwice));

    let mut first = slv.connect().await;
    assert_eq!(
        slv.enter(&link).await.err(),
        Some(End::Unknown.code()),
        "an old one"
    );
    assert_eq!(first.ask("active").await.unwrap()["id"], 7, "is no danger");
    let link = slv.shared.new_link();
    assert_eq!(first.read().await, Err(End::NewLink.code()));
    // The end of the old connection doesn't touch the new link.
    tokio::time::sleep(NOTHING_HAPPENS).await;
    assert!(slv.enter(&link).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_does_not_fit_ends_the_connection() {
    let slv = start();
    let request = json!({ "id": 1, "action": "active" }).to_string();
    for change in [
        (|frames| frames[1] = frames[0].clone()) as fn(&mut Vec<Vec<u8>>),
        |frames| frames.swap(0, 1),
        |frames| frames[0][3] ^= 1,
        |frames| drop(frames.remove(0)),
    ] {
        let mut visit = slv.connect().await;
        let mut frames = [&request, &request]
            .map(|r| visit.channel.seal(r.as_bytes()))
            .concat();
        change(&mut frames);
        for frame in frames {
            let _ = visit.socket.send(Message::Binary(frame.into())).await;
        }
        let mut end = visit.read().await;
        while end.is_ok() {
            end = visit.read().await;
        }
        assert_eq!(end, Err(End::Unreadable.code()));
        while slv.terminal.try_recv().is_ok() {}
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_ends_when_nobody_uses_it_or_when_the_page_has_gone() {
    let slv = start_with(Duration::from_secs(2));
    let mut visit = slv.connect().await;
    assert_eq!(visit.read().await, Err(End::Idle.code()));
    assert!(slv.has_ended(End::Idle));

    let slv = start();
    let visit = slv.connect().await;
    drop(visit);
    assert!(slv.has_ended(End::Gone));
    let mut visit = slv.connect().await;
    slv.shared.end(End::Quit);
    assert_eq!(visit.read().await, Err(End::Quit.code()));
}

/// Runs a test in a process of its own, with an empty folder for what SLV keeps. In there, the
/// folder of the test is the current one.
fn alone(name: &str, test: impl FnOnce(&Slv, &Path)) {
    const MARK: &str = "SLV_WEB_TEST_FOLDER";
    if let Some(folder) = std::env::var_os(MARK) {
        let folder = Path::new(&folder);
        let (handle, terminal) = Handle::new();
        let shared = Shared::new(folder.join("project"), 1, SOON, handle);
        return test(&Slv { shared, terminal }, folder);
    }
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("project")).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    for name in ["KEY", "BINDING", "PASSWORD"] {
        command.env_remove(format!("SLV_ENV_SECRET_{name}"));
    }
    let output = command
        .args([&format!("tests::{name}"), "--exact", "--nocapture"])
        .env(MARK, folder.path())
        .env("SLV_APP_DATA_DIR", folder.path().join("app"))
        .env("SSH_TTY", "so that nothing reaches the clipboard")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
}

impl Slv {
    fn act(&self, action: &str, with: Value) -> Result<Value, Value> {
        let request = json!({ "id": 1, "action": action, "with": with }).to_string();
        let messages = api::answer(&self.shared, request.as_bytes());
        let answer: Value = serde_json::from_slice(messages.last().unwrap()).unwrap();
        match answer.get("ok") {
            Some(value) => Ok(value.clone()),
            None => Err(answer["error"].clone()),
        }
    }

    fn entries(&self) -> Vec<String> {
        let messages = self.terminal.try_iter();
        let entry = |message| match message {
            ToTerminal::Happened(entry) => Some(entry.to_string()),
            _ => None,
        };
        messages.filter_map(entry).collect()
    }
}

fn new_key() -> (SecretKey, PublicKey) {
    let mut secret = SecretKey::new(KeyType::Environment).unwrap();
    let public = secret.public_key(false).unwrap();
    (secret, public)
}

#[test]
fn slv_remembers_what_the_user_likes() {
    alone("slv_remembers_what_the_user_likes", |slv, folder| {
        let known = || slv.act("state", json!({})).unwrap()["preferences"].clone();
        let none = json!({ "theme": null, "isGuideOpen": false, "isTreeHidden": false });
        assert_eq!(known(), none);
        let liked = json!({ "theme": "dark", "isGuideOpen": true, "isTreeHidden": true });
        slv.act("preferences", liked.clone()).unwrap();
        assert_eq!(known(), liked);
        assert!(slv.shared.new_link().ends_with(".dark"));
        assert!(slv.act("preferences", json!({ "theme": "blue" })).is_err());
        // Another version of SLV knows less, or something else has written the file.
        let file = folder.join("app/web.json");
        fs::write(&file, r#"{ "theme": "light" }"#).unwrap();
        assert_eq!(known()["theme"], "light");
        assert_eq!(known()["isTreeHidden"], false);
        fs::write(&file, "{").unwrap();
        assert_eq!(known(), none);
        assert!(slv.shared.new_link().rsplit_once('#').unwrap().1.len() == 43);
    });
}

#[test]
fn a_vault_can_be_used_from_its_first_secret_to_its_end() {
    alone(
        "a_vault_can_be_used_from_its_first_secret_to_its_end",
        |slv, folder| {
            let (secret, public) = new_key();
            let (_, other) = new_key();
            let [me, other] = [public, other].map(|key| key.to_slv_string().unwrap());
            slv.shared.set_access(crate::shared::Access {
                key: Some(secret),
                problem: None,
            });
            let new =
                json!({ "path": "apps/shop", "name": "", "readers": [me], "isClassic": true });
            let vault = slv.act("vault.new", new.clone()).unwrap();
            let path = "apps/shop.slv.yaml";
            assert_eq!(
                (&vault["path"], &vault["name"]),
                (&json!(path), &json!("shop"))
            );
            assert_eq!(
                (&vault["isOpen"], &vault["readers"][0]["isMe"]),
                (&json!(true), &json!(true))
            );
            assert_eq!(
                slv.act("vault.new", new).unwrap_err()["text"],
                "the vault exists already"
            );

            let put = |name: &str, value: Value, more: Value| {
                let mut with = json!({ "path": path, "name": name, "value": value });
                with.as_object_mut()
                    .unwrap()
                    .extend(more.as_object().unwrap().clone());
                slv.act("secret.put", with)
            };
            let vault = put("TOKEN", json!("zebra"), json!({})).unwrap();
            put("REGION", json!("eu"), json!({ "isPlain": true })).unwrap();
            let text = vault.to_string();
            assert!(
                !text.contains("zebra") && text.contains("SLV_VSS_"),
                "{text}"
            );
            assert_eq!(
                put("TOKEN", json!("x"), json!({})).unwrap_err()["kind"],
                "exists"
            );
            assert!(put("not a name", json!("x"), json!({})).is_err());

            let token = json!({ "path": path, "name": "TOKEN" });
            assert_eq!(
                slv.act("secret.show", token.clone()).unwrap()["value"],
                "zebra"
            );
            let copied = slv.act("secret.copy", token.clone()).unwrap();
            assert_eq!(
                copied,
                json!({ "isCopied": false, "value": "zebra" }),
                "over SSH"
            );

            // The page has seen an older state of the file.
            let old = json!({ "replace": true, "version": vault["version"] });
            assert_eq!(
                put("TOKEN", json!("x"), old).unwrap_err()["kind"],
                "changed"
            );
            let now = slv.act("vault", json!({ "path": path })).unwrap();
            let version = json!({ "replace": true, "version": now["version"] });
            put("TOKEN", json!("lion"), version).unwrap();
            // Without a value, only the way it is stored changes.
            put(
                "TOKEN",
                Value::Null,
                json!({ "replace": true, "isPlain": true }),
            )
            .unwrap();
            put("TOKEN", Value::Null, json!({ "replace": true })).unwrap();
            assert_eq!(
                slv.act("secret.show", token.clone()).unwrap()["value"],
                "lion"
            );

            let import = |more: Value| {
                let mut with = json!({ "path": path, "text": "TOKEN=1\nNEW=\"a b\"\n" });
                with.as_object_mut()
                    .unwrap()
                    .extend(more.as_object().unwrap().clone());
                slv.act("vault.import", with)
            };
            let names = import(json!({ "preview": true })).unwrap()["names"].clone();
            assert_eq!(
                names,
                json!([{ "name": "NEW", "exists": false }, { "name": "TOKEN", "exists": true }])
            );
            assert_eq!(import(json!({})).unwrap()["count"], 1, "one of them exists");
            assert_eq!(
                slv.act("secret.show", token.clone()).unwrap()["value"],
                "lion"
            );
            assert_eq!(import(json!({ "replace": true })).unwrap()["count"], 2);

            let export = |mode: &str| {
                let with = json!({ "path": path, "format": "env", "mode": mode });
                slv.act("vault.export", with).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            };
            assert_eq!(
                export("conceal"),
                "NEW=\"••••••••\"\nREGION=\"eu\"\nTOKEN=\"••••••••\"\n"
            );
            assert_eq!(export("show"), "NEW=\"a b\"\nREGION=\"eu\"\nTOKEN=\"1\"\n");

            let access = |action: &str, reader: &str| {
                slv.act(action, json!({ "path": path, "readers": [reader] }))
            };
            assert_eq!(
                access("vault.grant", &other).unwrap()["vault"]["readers"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                access("vault.grant", &other).unwrap()["added"],
                json!([]),
                "it is there already"
            );
            let vault = access("vault.revoke", &other).unwrap();
            assert_eq!(vault["readers"].as_array().unwrap().len(), 1);
            assert!(
                access("vault.revoke", &me).is_err(),
                "nobody could read it any more"
            );
            assert_eq!(slv.act("secret.show", token.clone()).unwrap()["value"], "1");

            let details =
                json!({ "path": path, "name": "web-shop", "namespace": "web", "type": "Opaque" });
            assert_eq!(
                slv.act("vault.update", details).unwrap()["namespace"],
                "web"
            );
            let details = json!({ "path": path, "name": "web-shop", "namespace": "", "type": "" });
            let vault = slv.act("vault.update", details).unwrap();
            assert_eq!(
                (&vault["namespace"], &vault["type"]),
                (&json!(""), &json!(""))
            );

            fs::write(
                folder.join("project/app.yaml"),
                "db:\n    password: hunter2\n    port: 5432\n",
            )
            .unwrap();
            let with = json!({ "path": path, "file": "app.yaml", "preview": true });
            let text = slv.act("vault.ref", with).unwrap()["text"].clone();
            assert_eq!(
                text,
                "db:\n    password: '{{SLV.web-shop.db__password}}'\n    port: 5432\n"
            );
            slv.act("vault.ref", json!({ "path": path, "file": "app.yaml" }))
                .unwrap();
            let deref = |mode: &str| {
                slv.act(
                    "vault.deref",
                    json!({ "path": path, "file": "app.yaml", "mode": mode }),
                )
                .unwrap()
            };
            assert!(
                deref("conceal")["text"]
                    .as_str()
                    .unwrap()
                    .contains("{{SLV.web-shop.")
            );
            assert!(deref("show")["text"].as_str().unwrap().contains("hunter2"));
            deref("write");
            let file = fs::read_to_string(folder.join("project/app.yaml")).unwrap();
            assert!(file.contains("hunter2"), "{file}");

            let names = json!({ "path": path, "names": ["NEW", "REGION"] });
            assert_eq!(
                slv.act("secret.remove", names).unwrap()["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            let renamed = slv
                .act(
                    "vault.rename",
                    json!({ "path": path, "file": "store.slv.yaml" }),
                )
                .unwrap();
            assert_eq!(renamed["path"], "apps/store.slv.yaml");
            let list = slv.act("vaults", Value::Null).unwrap();
            assert_eq!(
                list["vaults"][0]["secrets"],
                json!(["TOKEN", "db__password"])
            );
            assert_eq!(list["vaults"][0]["isOpen"], true);
            slv.act("vault.delete", json!({ "path": "apps/store.slv.yaml" }))
                .unwrap();
            assert_eq!(slv.act("vaults", Value::Null).unwrap()["vaults"], json!([]));

            let entries = slv.entries().join("\n");
            for entry in [
                "shown TOKEN apps/shop.slv.yaml",
                "copied TOKEN",
                "imported 2 secrets",
                "deleted",
            ] {
                assert!(entries.contains(entry), "{entry} is missing:\n{entries}");
            }
            for secret in ["zebra", "lion", "hunter2"] {
                assert!(!entries.contains(secret));
            }
        },
    );
}

#[test]
fn old_values_can_be_seen_and_come_back() {
    alone("old_values_can_be_seen_and_come_back", |slv, folder| {
        let git = |author: &str, args: &[&str]| {
            let email = format!("user.email={author}@example.com").to_lowercase();
            let mut command = Command::new("git");
            command.args(["-c", &format!("user.name={author}"), "-c", &email]);
            command.args(args).current_dir(folder.join("project"));
            let result = command.env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
            assert!(result.status.success(), "{args:?}: {result:?}");
        };
        let commit = |author: &str, message: &str| {
            git(author, &["add", "--all"]);
            git(author, &["commit", "--quiet", "--message", message]);
        };
        let use_key = |key: Option<&SecretKey>| {
            slv.shared.set_access(crate::shared::Access {
                key: key.cloned(),
                problem: None,
            });
        };
        let path = "shop.slv.yaml";
        let act = |action: &str, more: Value| {
            let mut with = json!({ "path": path });
            let more = more.as_object().unwrap().clone();
            with.as_object_mut().unwrap().extend(more);
            slv.act(action, with)
        };
        let put = |name: &str, value: &str, is_plain: bool| {
            let with =
                json!({ "name": name, "value": value, "isPlain": is_plain, "replace": true });
            act("secret.put", with).unwrap()
        };
        let show =
            |commit: &Value| act("secret.show", json!({ "name": "TOKEN", "commit": commit }));

        let (secret, me) = new_key();
        let (_, eve) = new_key();
        let [me, eve] = [me, eve].map(|key| key.to_slv_string().unwrap());
        use_key(Some(&secret));
        let readers = json!({ "readers": [me, eve], "isClassic": true });
        act("vault.new", readers).unwrap();
        let history = act("history", json!({})).unwrap();
        assert_eq!(
            (&history["isInGit"], &history["entries"]),
            (&json!(false), &json!([]))
        );

        git("Alice", &["init", "--quiet"]);
        put("TOKEN", "first", false);
        put("REGION", "eu", true);
        commit("Alice", "Add the vault");
        put("TOKEN", "second", false);
        commit("Bob", "Rotate the token");
        act("vault.revoke", json!({ "readers": [eve] })).unwrap();
        commit("Alice", "Eve has left");
        let version = put("TOKEN", "third", false)["version"].clone();

        let history = act("history", json!({})).unwrap();
        assert_eq!(
            (&history["isInGit"], &history["gap"]),
            (&json!(true), &Value::Null)
        );
        assert_eq!(history["version"], version);
        let last_changes = &history["lastChanges"];
        assert_eq!(
            last_changes,
            &json!({ "REGION": history["entries"][3]["commit"], "TOKEN": null })
        );
        let entries = history["entries"].as_array().unwrap();
        let tell = |entry: &Value| {
            let changes = entry["changes"].as_array().unwrap().iter();
            let changes = changes.map(|change| {
                let name = change["name"].as_str().unwrap_or("?");
                format!("{} {name}", change["type"].as_str().unwrap())
            });
            let author = entry["author"].as_str().unwrap_or("nobody");
            format!("{author}: {}", changes.collect::<Vec<_>>().join(", "))
        };
        assert_eq!(
            entries.iter().map(tell).collect::<Vec<_>>(),
            [
                "nobody: secretChanged TOKEN",
                "Alice: newKey ?, accessRemoved ?",
                "Bob: secretChanged TOKEN",
                "Alice: created ?, accessAdded ?, accessAdded ?, secretAdded REGION, secretAdded TOKEN",
            ]
        );
        let region = &entries[3]["changes"][3];
        assert_eq!(
            (&region["value"], &region["canRead"]),
            (&json!("eu"), &json!(true))
        );
        let token = &entries[3]["changes"][4];
        assert_eq!(
            (&token["value"], &token["canRead"]),
            (&Value::Null, &json!(true))
        );
        let [first, second] = [&token["valueIn"], &entries[2]["changes"][0]["valueIn"]];
        assert_eq!(first, &entries[3]["commit"]);
        let short_id = entries[3]["shortId"].as_str().unwrap();
        assert!(first.as_str().unwrap().starts_with(short_id));
        let reader = &entries[1]["changes"][1]["reader"];
        assert_eq!(
            (&reader["key"], &reader["isMe"]),
            (&json!(eve), &json!(false))
        );
        assert_eq!(entries[0]["changes"][0]["valueIn"], Value::Null);

        assert_eq!(show(first).unwrap()["value"], "first");
        assert_eq!(show(&Value::Null).unwrap()["value"], "third");
        let token = json!({ "name": "TOKEN", "commit": first });
        assert_eq!(act("secret.copy", token.clone()).unwrap()["value"], "first");

        // The page tells what would happen, before anybody decides.
        let restore = |commit: &Value, more: Value| {
            let mut with = json!({ "name": "TOKEN", "commit": commit });
            let more = more.as_object().unwrap().clone();
            with.as_object_mut().unwrap().extend(more);
            act("secret.restore", with)
        };
        let preview = restore(first, json!({ "preview": true })).unwrap();
        let (start, end) = preview["former"][0]
            .as_str()
            .and_then(|key| key.split_once('…'))
            .unwrap();
        assert!(eve.starts_with(start) && eve.ends_with(end), "{preview}");
        assert_eq!(
            (&preview["isLost"], &preview["isNew"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(
            show(&Value::Null).unwrap()["value"],
            "third",
            "nothing has changed"
        );
        let old = json!({ "version": "0123456789abcdef" });
        assert_eq!(restore(first, old).unwrap_err()["kind"], "changed");
        assert!(
            restore(&Value::Null, json!({})).is_err(),
            "only a commit has old values"
        );
        slv.entries();
        restore(first, json!({ "version": version })).unwrap();
        assert_eq!(slv.entries(), [format!("restored TOKEN {path}")]);
        assert_eq!(show(&Value::Null).unwrap()["value"], "first");
        show(second).unwrap();
        let commit_id = &second.as_str().unwrap()[..8];
        let log = slv.entries();
        assert_eq!(log[1], format!("shown TOKEN from {commit_id} {path}"));
        assert_eq!(
            act("history", json!({})).unwrap()["entries"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        commit("Alice", "Go back to the first token");

        // Somebody else sees the same, except for the values.
        for key in [None, Some(new_key().0)] {
            use_key(key.as_ref());
            let entries = act("history", json!({})).unwrap()["entries"].clone();
            assert_eq!(tell(&entries[3]), tell(&history["entries"][3]));
            assert_eq!(
                entries[3]["changes"][3]["canRead"], true,
                "it isn't encrypted"
            );
            assert_eq!(entries[3]["changes"][4]["canRead"], false);
            // Since then, the vault has a new key. But it had the one of today in the newest commit.
            assert_eq!(entries[3]["changes"][3]["canRestore"], true);
            assert_eq!(entries[3]["changes"][4]["canRestore"], false);
            assert_eq!(entries[0]["changes"][0]["canRead"], false);
            assert_eq!(entries[0]["changes"][0]["canRestore"], true);
            let failure = show(second).unwrap_err();
            assert_eq!(failure["kind"], "locked");
            assert_eq!(
                failure["text"],
                "Your environment can't open the vault as it was then."
            );
            assert_eq!(restore(second, json!({})).unwrap_err()["kind"], "locked");
        }
        // As long as the vault has the same key, nobody needs one.
        put("TOKEN", "fourth", false);
        let newest = act("history", json!({})).unwrap()["entries"][1]["commit"].clone();
        restore(&newest, json!({})).unwrap();
        use_key(Some(&secret));
        assert_eq!(show(&Value::Null).unwrap()["value"], "first");
        assert_eq!(
            act("history", json!({})).unwrap()["entries"][0]["commit"],
            newest
        );
    });
}

#[test]
fn there_is_no_way_out_of_the_folder() {
    alone("there_is_no_way_out_of_the_folder", |slv, folder| {
        let (_, key) = new_key();
        let outside = folder.join("outside.slv.yaml");
        Vault::new(
            outside.to_str().unwrap(),
            "",
            "",
            false,
            false,
            std::slice::from_ref(&key),
        )
        .unwrap();
        fs::write(folder.join("private.yaml"), "a: b\n").unwrap();
        let project = folder.join("project");
        fs::create_dir(project.join("sub")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(folder, project.join("way-out")).unwrap();
            symlink(folder.join("private.yaml"), project.join("linked.yaml")).unwrap();
        }
        // Only an administrator can make links like those on Windows, but everybody can make this one.
        #[cfg(windows)]
        {
            let mut link = Command::new("cmd");
            link.args(["/c", "mklink", "/J"]);
            link.arg(project.join("way-out")).arg(folder);
            assert!(link.status().unwrap().success());
            assert!(project.join("way-out/outside.slv.yaml").exists());
        }
        let absolute = outside.to_str().unwrap();
        let key = key.to_slv_string().unwrap();
        for path in [
            "../outside.slv.yaml",
            "sub/../../outside.slv.yaml",
            "./../outside.slv.yaml",
            "sub//../../outside.slv.yaml",
            "/etc/outside.slv.yaml",
            "way-out/outside.slv.yaml",
            "..\\outside.slv.yaml",
            "https://evil.example/x.slv.yaml",
            "http://127.0.0.1/x.slv.yaml",
            "sub/\u{0}.slv.yaml",
            absolute,
        ] {
            assert!(slv.act("vault", json!({ "path": path })).is_err(), "{path}");
            assert!(
                slv.act("history", json!({ "path": path })).is_err(),
                "{path}"
            );
            assert!(
                slv.act("vault.delete", json!({ "path": path })).is_err(),
                "{path}"
            );
            let new = json!({ "path": path.replace("outside", "new"), "readers": [key] });
            assert!(slv.act("vault.new", new).is_err(), "{path}");
        }
        assert!(
            slv.act(
                "vault.new",
                json!({ "path": "way-out/new/x", "readers": [key] })
            )
            .is_err()
        );
        assert!(!folder.join("new").exists());
        slv.act(
            "vault.new",
            json!({ "path": "sub/deeper/shop", "readers": [key] }),
        )
        .unwrap();
        let vault = "sub/deeper/shop.slv.yaml";
        for file in [
            "../private.yaml",
            "linked.yaml",
            "way-out/private.yaml",
            "sub",
            "missing.yaml",
            vault,
        ] {
            let with = json!({ "path": vault, "file": file, "preview": true });
            assert!(slv.act("vault.ref", with.clone()).is_err(), "{file}");
            if file != vault {
                assert!(slv.act("vault.import", with).is_err(), "{file}");
            }
        }
        for name in ["../x.slv.yaml", "sub/x.slv.yaml", "x.yaml", "", ".."] {
            let with = json!({ "path": vault, "file": name });
            assert!(slv.act("vault.rename", with).is_err(), "{name}");
        }
        assert!(slv.act("files", json!({ "folder": ".." })).is_err());
        assert!(slv.act("files", json!({ "folder": "way-out" })).is_err());
        let files = slv.act("files", json!({})).unwrap()["entries"].clone();
        assert_eq!(
            files,
            json!([{ "name": "sub", "isFolder": true, "size": files[0]["size"] }])
        );
        assert!(outside.exists() && slv.act("no such thing", Value::Null).is_err());
    });
}

/// Answers the questions in the terminal, one after another.
fn with_answers<T>(
    slv: &Slv,
    answers: &[Option<&str>],
    action: impl FnOnce() -> T + Send,
) -> (T, Vec<String>)
where
    T: Send,
{
    std::thread::scope(|scope| {
        let acting = scope.spawn(action);
        let mut questions = Vec::new();
        for answer in answers {
            loop {
                if let ToTerminal::Ask(question, sender) = slv.terminal.recv_timeout(SOON).unwrap()
                {
                    questions.push(match question {
                        Question::Secret {
                            text,
                            details,
                            problem,
                        } => format!("{text}|{details}|{problem}"),
                        Question::Confirm { text, .. } => text,
                    });
                    sender
                        .send(answer.map(|text| text.as_bytes().to_vec()))
                        .unwrap();
                    break;
                }
            }
        }
        (acting.join().unwrap(), questions)
    })
}

#[test]
fn passwords_are_only_entered_in_the_terminal() {
    alone("passwords_are_only_entered_in_the_terminal", |slv, _| {
        slv_core::input::set_asker(Some(slv.shared.asker.clone()));
        assert_eq!(
            slv.act("state", Value::Null).unwrap()["me"]["status"],
            "none"
        );
        let shared = Arc::clone(&slv.shared);
        let create = |answers: &[Option<&str>]| {
            let request = json!({ "id": 1, "action": "environment.new", "with": {
                "provider": "password", "name": "alice", "email": "alice@example.com",
                "tags": ["dev", " "], "isClassic": true,
            }});
            let shared = &shared;
            with_answers(slv, answers, move || {
                let messages = api::answer(shared, request.to_string().as_bytes());
                serde_json::from_slice::<Value>(messages.last().unwrap()).unwrap()
            })
        };
        let good = "Correct-Horse-1";
        let (result, _) = create(&[None]);
        assert_eq!(result["error"]["kind"], "declined");
        assert!(Environment::get_self().is_none());
        // Too weak, not the same twice, and then right. The keychain is not for tests.
        let answers = [
            Some("weak"),
            Some(good),
            Some("other"),
            Some(good),
            Some(good),
            None,
        ];
        let (result, questions) = create(&answers);
        assert_eq!(result["ok"]["environment"]["name"], "alice", "{result}");
        assert_eq!(result["ok"]["environment"]["isMe"], true);
        let rules = "alice|It needs at least 10 characters, an upper-case letter";
        assert!(
            questions[0].contains(rules) && questions[0].ends_with('|'),
            "{questions:?}"
        );
        assert!(
            questions[1].contains("|Try again: the password still needs at least 10 characters"),
            "{questions:?}"
        );
        assert!(questions[3].contains("not the same"), "{questions:?}");
        assert_eq!(questions[5], "Remember this password?");
        let text = result.to_string();
        assert!(!text.contains(good) && !text.contains("SLV_ESB_"), "{text}");
        assert_eq!(
            slv.act("state", Value::Null).unwrap()["me"]["status"],
            "open"
        );

        // Another one would replace it, and that needs a clear word.
        let (result, questions) = create(&[None]);
        assert_eq!(result["error"]["kind"], "declined");
        assert!(questions[0].contains("Replace your environment alice"));

        slv.shared.forget();
        let me = slv.act("state", Value::Null).unwrap()["me"].clone();
        assert_eq!(
            (&me["status"], &me["environment"]["name"]),
            (&json!("closed"), &json!("alice"))
        );
        let shared = &slv.shared;
        let (_, questions) = with_answers(slv, &[None], move || api::open_environment(shared));
        assert!(
            questions[0].starts_with("Password of your environment alice|"),
            "{questions:?}"
        );
        assert!(slv.shared.access().key.is_none() && slv.shared.access().problem.is_some());
        // A definition never has the binding to a password in it.
        let key = me["environment"]["key"].clone();
        let details = slv.act("environment", json!({ "key": key })).unwrap();
        let definition = details["definition"].as_str().unwrap();
        assert_eq!(Environment::from_def_str(definition).unwrap().binding, "");
        let binding = json!({ "key": key, "part": "binding" });
        let binding = slv.act("environment.reveal", binding).unwrap()["value"].clone();
        assert!(binding.as_str().unwrap().starts_with("SLV_ESB_"));
        slv_core::input::set_asker(None);
    });
}

#[test]
fn a_new_secret_key_is_only_shown_when_somebody_asks() {
    alone(
        "a_new_secret_key_is_only_shown_when_somebody_asks",
        |slv, _| {
            let new =
                json!({ "provider": "direct", "name": "ci", "tags": ["dev"], "isClassic": true });
            let created = slv.act("environment.new", new).unwrap();
            assert_eq!(created["hasSecretKey"], true);
            assert!(!created.to_string().contains("SLV_ESK_"));
            let key = created["environment"]["key"].clone();
            let reveal = json!({ "key": key, "part": "key" });
            let shown = slv.act("environment.reveal", reveal.clone()).unwrap();
            let mut secret = SecretKey::from_string(shown["value"].as_str().unwrap()).unwrap();
            let public = secret.public_key(false).unwrap().to_slv_string().unwrap();
            assert_eq!(json!(public), key);
            slv.shared.end(End::Quit);
            assert!(
                slv.act("environment.reveal", reveal).is_err(),
                "SLV doesn't keep it"
            );
            // Without a profile, there is nowhere to add it, and no key without a place for it.
            let new = json!({ "provider": "direct", "name": "ci", "add": true });
            assert_eq!(
                slv.act("environment.new", new).unwrap_err()["kind"],
                "no-profile"
            );
            let file =
                json!({ "provider": "aws", "name": "x", "inputs": { "rsa-pubkey": "/etc/passwd" }});
            let error = slv.act("environment.new", file).unwrap_err();
            assert!(
                error["text"]
                    .as_str()
                    .unwrap()
                    .starts_with("Paste the public key itself")
            );
            let (_, other) = Environment::new("x", SERVICE, false).unwrap();
            assert!(
                slv.act(
                    "environment.read",
                    json!({ "definition": other.to_slv_string() })
                )
                .is_err()
            );
        },
    );
}

/// Whoever follows the guide in the release of a fork has to end up at the fork.
#[test]
fn the_guide_leads_to_where_the_program_comes_from() {
    let written = page::written_guide();
    let same = page::localize(&written, "amagioss/slv", "https://slv.sh");
    assert!(same == written, "nothing changes for the original");

    let guide = page::localize(&written, "Example/Fork", "https://example.com/fork");
    for name in ["amagioss", "https://slv.sh"] {
        assert!(!guide.contains(name), "{name} is still there");
    }
    for name in [
        "https://example.com/fork/charts",
        "https://example.com/fork/scripts/install.sh",
        "https://github.com/Example/Fork/releases",
        "Example/Fork@v0",
        // A Homebrew tap has a name of its own, and images are in lower case.
        "Example/slv/slv",
        "ghcr.io/example/fork:latest",
        // Kubernetes knows the resource by this name, wherever SLV comes from.
        "slvs.slv.sh",
    ] {
        assert!(guide.contains(name), "{name} is missing");
    }
    assert!(serde_json::from_str::<Value>(&guide).unwrap()["sections"].is_array());
}
