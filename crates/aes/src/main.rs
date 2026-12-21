//! `aes`: the pipeline from the command line. Diagnostics go to stdout as a JSON array
//! (exit 1); I/O failures go to stderr (exit 2).

use aes_ir::{Diagnostic, Scene, Severity, canonical_json};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(about = "AI-first 3D motion graphics: DSL program -> IR -> pixels")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a DSL program and print its IR as canonical JSON.
    Compile { program: PathBuf },
    /// Check an IR file's structure.
    Validate { ir: PathBuf },
    /// Render an IR file: draft views, or with --spp a production video.
    Render {
        ir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        spp: Option<u32>,
    },
    /// Print the nodes and sections that differ between two IR files.
    Diff { before: PathBuf, after: PathBuf },
    /// Write the resolved scene as glTF.
    Export {
        ir: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Direct a brief (a text file) with the LLM loop.
    Agent { brief: PathBuf },
    /// Run the H1 evaluation over a directory of briefs.
    Eval { tasks: PathBuf },
}

enum Fail {
    Found(Vec<Diagnostic>),
    Io(String),
}

fn read(path: &Path) -> Result<String, Fail> {
    std::fs::read_to_string(path).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))
}

fn read_ir(path: &Path) -> Result<Scene, Fail> {
    let value = serde_json::from_str(&read(path)?).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))?;
    Scene::from_value(value).map_err(Fail::Found)
}

fn run(cmd: Cmd) -> Result<(), Fail> {
    match cmd {
        Cmd::Compile { program } => {
            let scene = aes_dsl::compile(&read(&program)?).map_err(Fail::Found)?;
            println!("{}", canonical_json(&scene));
        }
        Cmd::Validate { ir } => {
            let found = read_ir(&ir)?.validate();
            if found.iter().any(|d| d.severity == Severity::Error) {
                return Err(Fail::Found(found));
            }
            println!("{}", serde_json::to_string(&found).expect("diagnostics serialize"));
        }
        Cmd::Diff { before, after } => {
            for key in read_ir(&before)?.diff(&read_ir(&after)?).map_err(Fail::Found)? {
                println!("{key}");
            }
        }
        Cmd::Render { .. } => todo!("resolve; draft views, or production frames -> grade -> overlays -> Encoder"),
        Cmd::Export { .. } => todo!("resolve; write the rest pose as glTF"),
        Cmd::Agent { .. } => todo!("Anthropic::from_env; aes_agent::direct with DslEngine and an Engine"),
        Cmd::Eval { .. } => todo!("each brief under both backends with equal budgets; aes_agent::metrics"),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse().cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Found(found)) => {
            println!("{}", serde_json::to_string(&found).expect("diagnostics serialize"));
            ExitCode::from(1)
        }
        Err(Fail::Io(e)) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
