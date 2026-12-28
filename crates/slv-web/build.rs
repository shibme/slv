//! Puts the page into the program, compressed. It is made with `npm run app` in the folder `website`
//! and part of the repository, so nobody needs Node.js to build SLV.

use flate2::Compression;
use flate2::write::GzEncoder;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=page");
    let out = env::var("OUT_DIR").expect("a folder for the result");
    let mut names: Vec<String> = fs::read_dir("page")
        .expect("the page")
        .map(|entry| entry.expect("a file").file_name().into_string())
        .map(|name| name.expect("a plain name"))
        .collect();
    names.sort();
    let mut table = String::from("&[\n");
    for name in names {
        let content = fs::read(Path::new("page").join(&name)).expect("a file of the page");
        let mut file = GzEncoder::new(Vec::new(), Compression::best());
        file.write_all(&content).expect("a compressed file");
        let target = Path::new(&out).join(format!("{name}.gz"));
        fs::write(&target, file.finish().expect("a compressed file")).expect("room for the file");
        writeln!(table, "    ({name:?}, include_bytes!({target:?})),").expect("a longer table");
    }
    table.push(']');
    fs::write(Path::new(&out).join("page.rs"), table).expect("room for the table");
}
