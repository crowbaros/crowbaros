//! Writes `wire/src/protocol/` from `protocols/*.xml`.

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn run() -> Result<(), String> {
    let root = fulcrum_codegen::repository()?;
    let files = fulcrum_codegen::generate(&root.join("protocols"))?;
    let dir = root.join("wire/src/protocol");
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for (name, contents) in files {
        let path = dir.join(&name);
        std::fs::write(&path, contents).map_err(|error| format!("{}: {error}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("fulcrum-codegen: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
