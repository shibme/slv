//! Files from web servers: vaults, and the files of profiles.

use crate::commons;
use crate::config;
use crate::notices;
use reqwest::blocking::{Client, ClientBuilder};
use reqwest::redirect::Policy;
use reqwest::{StatusCode, Url};
use std::io::Read;
use std::time::Duration;
use thiserror::Error;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 10;
/// Far more than any of these files has.
const MAX_SIZE: usize = 64 * 1024 * 1024;

/// Why there is no file, although the server hasn't said that it doesn't exist.
#[derive(Debug, Error)]
pub(crate) enum Problem {
    #[error("the server has answered with {0}")]
    Status(StatusCode),
    #[error("{0}")]
    Other(String),
}

impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self::Other(text)
    }
}

impl Problem {
    /// Some servers, such as those of Amazon S3, also say that about a file that doesn't exist.
    pub(crate) fn is_refusal(&self) -> bool {
        matches!(
            self,
            Self::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
        )
    }
}

/// True if nothing protects the connection to an address, so that others on the way can read and
/// change everything. Nobody is on the way to this machine itself.
pub(crate) fn is_exposed(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    let is_local = match url.host() {
        Some(url::Host::Domain(name)) => {
            name.eq_ignore_ascii_case("localhost") || name.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => true,
    };
    matches!(url.scheme(), "http" | "git") && !is_local
}

/// True if there is a name or a password in an address.
pub(crate) fn has_login(address: &str) -> bool {
    let url = Url::parse(address);
    url.is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
}

/// An address as others may see it.
pub(crate) fn without_login(address: &str) -> String {
    let Ok(mut url) = Url::parse(address).map_err(drop) else {
        return address.to_string();
    };
    if !has_login(address) {
        return address.to_string();
    }
    let _ = url.set_password(None);
    if matches!(url.scheme(), "http" | "https") {
        let _ = url.set_username("");
    }
    url.to_string()
}

/// The server of an address, without anything that could be secret.
pub(crate) fn server_of(address: &str) -> String {
    match Url::parse(address) {
        Ok(url) => format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default()),
        Err(_) => address.to_string(),
    }
}

/// A client for web servers. Without root certificates, which many small containers don't have, it
/// could not trust any of them.
pub(crate) fn new_client(settings: ClientBuilder) -> Result<Client, String> {
    settings.build().map_err(|error| {
        let reason = commons::describe(&error);
        match reason.contains("No CA certificates") {
            true => "this system has no root certificates, so SLV can't trust any server. Install them, for example with the package ca-certificates".to_string(),
            false => reason,
        }
    })
}

/// Reads a file. It is empty if it doesn't exist. `credentials` is the name and the value of a
/// header, which only the server of this address will see.
pub(crate) fn get(address: &str, credentials: Option<(&str, &str)>) -> Result<Vec<u8>, Problem> {
    get_up_to(address, credentials, MAX_SIZE)
}

fn get_up_to(
    address: &str,
    mut credentials: Option<(&str, &str)>,
    max_size: usize,
) -> Result<Vec<u8>, Problem> {
    let settings = Client::builder()
        .user_agent(config::user_agent())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        // The client would only leave out the header `Authorization` for another server.
        .redirect(Policy::none());
    let client = new_client(settings)?;
    let mut url = Url::parse(address).map_err(|error| format!("{address}: {error}"))?;
    for _ in 0..=MAX_REDIRECTS {
        let mut request = client.get(url.clone());
        if let Some((name, value)) = credentials {
            request = request.header(name, value);
        }
        let response = request.send().map_err(|error| match error.is_builder() {
            true => commons::describe(&error),
            false => {
                let server = server_of(url.as_str());
                format!("{server} can't be reached: {}", commons::root_cause(&error))
            }
        })?;
        let status = response.status();
        let location = response.headers().get(reqwest::header::LOCATION);
        if status.is_redirection()
            && let Some(location) = location
        {
            let location = String::from_utf8_lossy(location.as_bytes());
            let next = url.join(&location).map_err(|error| error.to_string())?;
            if !matches!(next.scheme(), "http" | "https") {
                let text = format!("{address} leads to {next}, which is no web address");
                return Err(text.into());
            }
            if is_exposed(next.as_str()) && !is_exposed(url.as_str()) {
                notices::add(format!(
                    "{} leads to {}, where others on the way can read and change everything",
                    server_of(url.as_str()),
                    server_of(next.as_str())
                ));
            }
            if !is_same_server(&url, &next) {
                credentials = None;
            }
            url = next;
            continue;
        }
        if status == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if status != StatusCode::OK {
            return Err(Problem::Status(status));
        }
        let mut content = Vec::new();
        response
            .take(max_size as u64 + 1)
            .read_to_end(&mut content)
            .map_err(|error| format!("failed to read response body: {error}"))?;
        if content.len() > max_size {
            return Err(format!("{address} is larger than {max_size} bytes").into());
        }
        return Ok(content);
    }
    Err(format!("{address} leads to one address after another").into())
}

/// True if both addresses belong to the same server. It may change to an encrypted connection.
fn is_same_server(from: &Url, to: &Url) -> bool {
    let is_upgrade = from.scheme() == "http" && to.scheme() == "https";
    from.host() == to.host() && (is_upgrade || from.origin() == to.origin())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    type Requests = Arc<Mutex<Vec<String>>>;

    /// Answers every request, given its path, with the start of an answer up to its headers.
    fn serve(answer: impl Fn(&str) -> String + Send + 'static) -> (String, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Requests::default();
        let seen = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buffer = [0u8; 8192];
                let length = stream.read(&mut buffer).unwrap();
                let request = String::from_utf8_lossy(&buffer[..length]).to_lowercase();
                let path = request.split(' ').nth(1).unwrap_or_default().to_string();
                seen.lock().unwrap().push(request);
                let _ = stream.write_all(answer(&path).as_bytes());
            }
        });
        (address, requests)
    }

    fn page(status: u16, headers: &str, body: &str) -> String {
        let length = body.len();
        format!(
            "HTTP/1.1 {status} X\r\nConnection: close\r\n{headers}Content-Length: {length}\r\n\r\n{body}"
        )
    }

    #[test]
    fn a_missing_file_is_empty_and_everything_else_is_an_error() {
        let (server, requests) = serve(|path| match path {
            "/ok" => page(200, "", "body-ok"),
            "/missing" => page(404, "", "not here"),
            "/denied" => page(403, "", "ask somebody"),
            "/loop" => page(302, "Location: /loop\r\n", ""),
            "/file" => page(302, "Location: file:///etc/passwd\r\n", ""),
            _ => page(500, "", "boom"),
        });
        let get = |path: &str| {
            let content = get_up_to(&format!("{server}{path}"), Some(("X-Test", "value")), 7);
            content.map_err(|problem| (problem.is_refusal(), problem.to_string()))
        };
        assert_eq!(get("/ok").unwrap(), b"body-ok");
        assert_eq!(get("/missing").unwrap(), b"");
        let answer = |text: &str| format!("the server has answered with {text}");
        assert_eq!(
            get("/error").unwrap_err(),
            (false, answer("500 Internal Server Error"))
        );
        assert_eq!(get("/denied").unwrap_err(), (true, answer("403 Forbidden")));
        let (_, error) = get("/loop").unwrap_err();
        assert!(error.contains("one address after another"), "{error}");
        let (_, error) = get("/file").unwrap_err();
        assert!(error.contains("no web address"), "{error}");
        let request = &requests.lock().unwrap()[0];
        assert!(request.starts_with("get /ok http/1.1"), "{request}");
        assert!(request.contains("x-test: value"), "{request}");
        assert!(request.contains("user-agent: slv-"), "{request}");
        assert!(super::get("not-a-url", None).is_err());
        assert!(super::get(&server, Some(("bad header", "v"))).is_err());
        let refused = super::get("http://127.0.0.1:1/", None).unwrap_err();
        let refused = refused.to_string();
        assert!(
            refused.starts_with("http://127.0.0.1 can't be reached: "),
            "{refused}"
        );
        assert!(refused.to_lowercase().contains("refused"), "{refused}");
    }

    #[test]
    fn a_file_that_never_ends_is_no_problem() {
        let (server, _) = serve(|path| match path {
            "/announced" => page(200, "", "12345678"),
            _ => "HTTP/1.1 200 X\r\nConnection: close\r\n\r\n12345678".to_string(),
        });
        for path in ["/announced", "/not"] {
            let error = get_up_to(&format!("{server}{path}"), None, 7).unwrap_err();
            let error = error.to_string();
            assert!(error.ends_with("is larger than 7 bytes"), "{error}");
            assert!(get_up_to(&format!("{server}{path}"), None, 8).is_ok());
        }
    }

    #[test]
    fn credentials_stay_with_their_server() {
        let (other, seen_by_other) = serve(|_| page(200, "", "from the other"));
        let target = other.clone();
        let (server, requests) = serve(move |path| match path {
            "/here" => page(307, "Location: there\r\n", ""),
            "/away" => page(302, &format!("Location: {target}/x\r\n"), ""),
            _ => page(200, "", "from the first"),
        });
        for header in ["Authorization", "PRIVATE-TOKEN", "Cookie"] {
            let credentials = Some((header, "secret"));
            let get = |path: &str| get(&format!("{server}{path}"), credentials).unwrap();
            assert_eq!(get("/here"), b"from the first");
            assert_eq!(get("/away"), b"from the other");
        }
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 9);
        assert!(requests.iter().all(|request| request.contains(": secret")));
        let seen_by_other = seen_by_other.lock().unwrap();
        assert_eq!(seen_by_other.len(), 3);
        assert!(!seen_by_other.concat().contains("secret"));

        let same = |from, to| is_same_server(&Url::parse(from).unwrap(), &Url::parse(to).unwrap());
        assert!(same("https://a.example/x", "https://a.example/y"));
        assert!(same("http://a.example/", "https://a.example/"));
        assert!(!same("https://a.example/", "http://a.example/"));
        assert!(!same("https://a.example/", "https://a.example:8443/"));
        assert!(!same("https://a.example/", "https://b.a.example/"));
    }

    #[test]
    fn an_address_is_shown_without_what_is_secret_in_it() {
        for (address, shown) in [
            (
                "https://alice:token@example.com/x.git",
                "https://example.com/x.git",
            ),
            (
                "https://token@example.com/x.git",
                "https://example.com/x.git",
            ),
            ("https://example.com/x.git", "https://example.com/x.git"),
            (
                "ssh://git:secret@example.com/x.git",
                "ssh://git@example.com/x.git",
            ),
            ("git@example.com:team/x.git", "git@example.com:team/x.git"),
            ("/srv/profiles", "/srv/profiles"),
        ] {
            assert_eq!(without_login(address), shown);
        }
    }

    #[test]
    fn a_connection_needs_encryption_unless_it_stays_here() {
        for address in [
            "http://example.com/x",
            "HTTP://example.com",
            "git://example.com/x.git",
            "http://10.0.0.1/",
            "http://localhost.example.com/",
        ] {
            assert!(is_exposed(address), "{address}");
        }
        for address in [
            "https://example.com/x",
            "ssh://git@example.com/x.git",
            "git@example.com:x/y.git",
            "http://localhost:8080/",
            "http://app.localhost/",
            "http://127.0.0.1/",
            "http://[::1]:80/",
            "vault.slv.yaml",
        ] {
            assert!(!is_exposed(address), "{address}");
        }
        let address = "https://user:password@example.com/x?token=1";
        assert_eq!(server_of(address), "https://example.com");
        assert!(has_login(address) && has_login("http://token@example.com"));
        assert!(!has_login("https://example.com/@scope/x"));
    }
}
