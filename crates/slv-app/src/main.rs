//! One program for everything. `SLV_MODE` decides whether it is the command or the operator.

#![forbid(unsafe_code)]

fn main() {
    let mode = std::env::var("SLV_MODE")
        .unwrap_or_default()
        .to_ascii_lowercase();

    let result = match mode.as_str() {
        "k8s_operator" | "k8s-operator" => slv_k8s::run_operator(),
        "k8s_job" | "k8s-job" => slv_k8s::run_job(),
        _ => {
            std::process::exit(slv_cli::run());
        }
    };

    if let Err(err) = result {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
