//! The files of the page, which are part of the program.

use slv_core::config;

/// Each with its name, compressed with gzip.
static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/page.rs"));

pub struct File {
    pub kind: &'static str,
    pub content: &'static [u8],
}

/// These only go through the encrypted connection.
const INTERNAL: [&str; 1] = ["guide.json"];

fn kind_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "json" => "application/json",
        _ => "text/plain; charset=utf-8",
    }
}

fn content_of(name: &str) -> Option<&'static [u8]> {
    let mut files = FILES.iter();
    Some(files.find(|(other, _)| *other == name)?.1)
}

pub fn find(path: &str) -> Option<File> {
    let name = match path.strip_prefix('/')? {
        "" => "index.html",
        name => name,
    };
    if INTERNAL.contains(&name) {
        return None;
    }
    Some(File {
        kind: kind_of(name),
        content: content_of(name)?,
    })
}

/// The documentation of this version. Its commands and links lead to where this build comes from.
pub fn guide() -> String {
    localize(
        &written_guide(),
        config::REPOSITORY,
        config::REPOSITORY_WEBSITE,
    )
}

/// The documentation with the names of the original repository.
pub fn written_guide() -> String {
    use std::io::Read;
    let content = content_of("guide.json").expect("the guide");
    let mut text = String::new();
    let mut reader = flate2::read::GzDecoder::new(content);
    reader.read_to_string(&mut text).expect("a complete guide");
    text
}

/// The website of a fork has the same rule, in `website/src/site.ts`.
pub fn localize(text: &str, repository: &str, website: &str) -> String {
    let owner = repository.split('/').next().unwrap_or_default();
    let image = format!("ghcr.io/{}", repository.to_lowercase());
    text.replace("ghcr.io/amagioss/slv", &image)
        // The name of a Homebrew tap
        .replace("amagioss/slv/slv", &format!("{owner}/slv/slv"))
        .replace("amagioss/slv", repository)
        .replace("https://slv.sh", website)
}
