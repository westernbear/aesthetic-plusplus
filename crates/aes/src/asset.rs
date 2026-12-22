//! `aes asset`: what a registry holds, and adding to it.

use crate::{Assets, Fail, io};
use aes_assets::{Asset, Kind, License};
use std::path::PathBuf;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Add a file under a key, once it decodes: a .glb or .gltf mesh, a .png, .jpg or .webp
    /// image, a .hdr sky, or a .ttf or .otf font. A key already there gets the new file.
    Ingest {
        key: String,
        file: PathBuf,
        /// On what terms the file may be used.
        #[arg(long)]
        license: Terms,
        /// Whom the license asks to credit.
        #[arg(long, required_if_eq_any([("license", "cc-by"), ("license", "ofl")]))]
        credit: Option<String>,
        /// Where the file came from, such as a URL; its path without this.
        #[arg(long)]
        source: Option<String>,
        /// A name for each connected part of a mesh, in order.
        #[arg(long = "part")]
        parts: Vec<String>,
        /// The first registry takes the file.
        #[command(flatten)]
        assets: Assets,
    },
    /// Print every asset as JSON, by key.
    List {
        #[command(flatten)]
        assets: Assets,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Terms {
    /// Yours, for your own scenes.
    Owned,
    Cc0,
    CcBy,
    /// SIL Open Font License.
    Ofl,
}

pub fn run(cmd: Cmd) -> Result<(), Fail> {
    match cmd {
        Cmd::Ingest { key, file, license, credit, source, parts, assets } => {
            let kind = match file.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
                Some("glb" | "gltf") => Kind::Mesh,
                Some("png" | "jpg" | "jpeg" | "webp") => Kind::Image,
                Some("hdr") => Kind::Hdri,
                Some("ttf" | "otf") => Kind::Font,
                _ => return Err(Fail::Io(format!("{}: no asset has this extension", file.display()))),
            };
            let credit = credit.unwrap_or_default();
            let license = match license {
                Terms::Owned => License::Owned,
                Terms::Cc0 => License::Cc0,
                Terms::CcBy => License::CcBy { credit },
                Terms::Ofl => License::Ofl { credit },
            };
            let source = source.unwrap_or_else(|| file.display().to_string());
            let bytes = io(std::fs::read(&file), &file)?;
            io(assets.open()?.ingest(&key, &bytes, Asset { kind, license, source, parts }), &file)
        }
        Cmd::List { assets } => {
            println!("{}", serde_json::to_string(&assets.open()?.entries).expect("entries serialize"));
            Ok(())
        }
    }
}
