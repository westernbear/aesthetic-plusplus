//! The fonts text is drawn with. They come only from the folders the caller names, so a scene
//! looks the same on every machine. Which one stands in for which is Keepframe's choice
//! (`fonts/raster.py` and `fonts/registry.py`).

use crate::picture::inside;
use crate::scene::{Font, Source};
use crate::{MISSING_FONT, STAND_IN_FONT};
use aes_ir::Diagnostic;
use serde::Deserialize;
use skrifa::instance::Location;
use skrifa::raw::TableProvider;
use skrifa::raw::tables::os2::SelectionFlags;
use skrifa::{FontRef, MetadataProvider};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a name that is nobody's font is drawn with.
const STAND_IN: &str = "Inter";

/// Font files by family.
#[derive(Default)]
pub struct Fonts {
    /// In the order of the folders: the first folder that has a family has all of it.
    files: Vec<File>,
    read: BTreeMap<PathBuf, Arc<Vec<u8>>>,
}

#[derive(Clone)]
struct File {
    folder: PathBuf,
    path: String,
    family: String,
    category: String,
    weights: [f64; 2],
    italic: bool,
}

/// `manifest.json`: the set that comes with Keepframe.
#[derive(Deserialize)]
struct Manifest {
    families: Vec<Family>,
}

#[derive(Deserialize)]
struct Family {
    family: String,
    category: String,
    files: Vec<FamilyFile>,
}

#[derive(Deserialize)]
struct FamilyFile {
    file: String,
    axes: Axes,
    #[serde(default)]
    italic: bool,
}

#[derive(Deserialize)]
struct Axes {
    wght: [f64; 2],
}

/// `index.json`: what was uploaded to a project.
#[derive(Deserialize)]
struct Index {
    fonts: Vec<Upload>,
}

#[derive(Deserialize)]
struct Upload {
    family: String,
    file: String,
    weight_range: Option<[f64; 2]>,
    style: Option<String>,
    category: Option<String>,
}

impl Fonts {
    /// Reads what each folder lists, a project's own (`index.json`) or Keepframe's set
    /// (`manifest.json`). A family in two folders comes from the first.
    pub fn open(folders: &[PathBuf]) -> Result<Fonts, String> {
        let mut files = vec![];
        for folder in folders {
            let list = |name: &str| std::fs::read_to_string(folder.join(name));
            let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", folder.display());
            if let Ok(text) = list("index.json") {
                let index: Index = serde_json::from_str(&text).map_err(|e| bad(&e))?;
                files.extend(index.fonts.into_iter().map(|f| File {
                    folder: folder.clone(),
                    path: f.file,
                    family: f.family,
                    category: f.category.unwrap_or_default(),
                    weights: f.weight_range.unwrap_or([400.0; 2]),
                    italic: f.style.is_some_and(|s| s.to_lowercase().contains("italic")),
                }));
                continue;
            }
            let text =
                list("manifest.json").map_err(|_| bad(&"no manifest.json or index.json that lists its fonts"))?;
            let manifest: Manifest = serde_json::from_str(&text).map_err(|e| bad(&e))?;
            files.extend(manifest.families.into_iter().flat_map(|family| {
                let folder = folder.join("files");
                family.files.into_iter().map(move |f| File {
                    folder: folder.clone(),
                    path: f.file,
                    family: family.family.clone(),
                    category: family.category.clone(),
                    weights: f.axes.wght,
                    italic: f.italic,
                })
            }));
        }
        Ok(Fonts { files, read: BTreeMap::new() })
    }

    fn find(&self, family: &str, weight: f64) -> Option<File> {
        let same = |f: &&File| f.family.to_lowercase() == family.to_lowercase();
        let first = self.files.iter().find(same)?;
        let far = |f: &File| (weight - weight.clamp(f.weights[0], f.weights[1])).abs();
        let family = self.files.iter().filter(same).filter(|f| f.folder == first.folder);
        family.min_by(|a, b| a.italic.cmp(&b.italic).then(far(a).total_cmp(&far(b)))).cloned()
    }

    fn face(&mut self, folder: &Path, path: &str, weight: f64) -> Result<Face, String> {
        let file = inside(folder, path)?;
        let data = match self.read.get(&file) {
            Some(data) => data.clone(),
            None => {
                let raw = std::fs::read(&file).map_err(|e| format!("{path}: {e}"))?;
                let data = match raw.get(..4) {
                    Some(b"wOF2") => wuff::decompress_woff2(&raw).map_err(|e| format!("{path}: {e:?}"))?,
                    Some(b"wOFF") => wuff::decompress_woff1(&raw).map_err(|e| format!("{path}: {e:?}"))?,
                    _ => raw,
                };
                self.read.entry(file).or_insert(Arc::new(data)).clone()
            }
        };
        Face::new(data, weight).ok_or_else(|| format!("{path} is not a font"))
    }

    /// What `text` of the element `at` is drawn with, in a scene saved in `dir`. `None` where
    /// drawing it would be a lie: `found` says why.
    pub fn resolve(
        &mut self,
        at: &str,
        font: &Font,
        text: &str,
        dir: &Path,
        found: &mut Vec<Diagnostic>,
    ) -> Option<Faces> {
        let weight = font.weight.round().clamp(100.0, 900.0);
        let name = &font.family_guess;
        let mut say = |code, message: String| found.push(Diagnostic::new(code, Some(at.into()), message));
        let mut category = String::new();
        let mut named = true;
        let primary = if let Some(file) = &font.file {
            self.face(dir, file, weight)
        } else {
            let mut file = self.find(name, weight);
            if file.is_none() {
                named = false;
                if font.source == Source::Uploaded {
                    say(&MISSING_FONT, format!("{name} was uploaded, but no font folder lists it"));
                    return None;
                }
                let stand_in = match name.to_lowercase().as_str() {
                    "serif" | "ui-serif" => "Source Serif 4",
                    "monospace" | "ui-monospace" => "JetBrains Mono",
                    "cursive" => "Dancing Script",
                    _ => STAND_IN,
                };
                file = self.find(stand_in, weight).or_else(|| self.find(STAND_IN, weight));
                file = file.or_else(|| self.find(&self.files.first()?.family, weight));
                if let Some(file) = &file {
                    say(&STAND_IN_FONT, format!("{name} is drawn with {}", file.family));
                }
            }
            let Some(file) = file else {
                say(&MISSING_FONT, format!("there are no fonts to draw {name} with"));
                return None;
            };
            category = file.category;
            self.face(&file.folder, &file.path, weight)
        };
        let primary = primary.map_err(|e| say(&MISSING_FONT, e)).ok()?;

        let mut fallback = None;
        if let Some(family) = &font.fallback {
            let weight = font.fallback_weight.unwrap_or(weight).round().clamp(100.0, 900.0);
            fallback = self.find(family, weight).map(|file| (file, weight, font.fallback_scale.clamp(0.25, 4.0)));
        }
        let hangul = |c: char| matches!(c, '\u{ac00}'..='\u{d7a3}' | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}');
        if fallback.is_none() && text.chars().any(|c| hangul(c) && !primary.has(c)) {
            let (family, weight) = match category.as_str() {
                "humanist_sans" | "rounded_sans" => ("Noto Sans KR", weight),
                "serif" | "slab" => ("Noto Serif KR", weight),
                "handwriting" => ("Nanum Pen Script", 400.0),
                _ => ("Pretendard", weight),
            };
            let weight = ((weight / 100.0 + 0.5).floor() * 100.0).clamp(100.0, 900.0);
            fallback = self.find(family, weight).map(|file| (file, weight, 1.0));
        }
        let fallback = match fallback {
            Some((file, weight, scale)) => match self.face(&file.folder, &file.path, weight) {
                Ok(face) => Some((face, scale)),
                Err(e) => {
                    say(&MISSING_FONT, e);
                    return None;
                }
            },
            None => None,
        };
        Some(Faces { primary, fallback, named })
    }
}

/// What one text is drawn with.
pub struct Faces {
    pub primary: Face,
    /// For what the primary lacks, and how much larger it is set.
    pub fallback: Option<(Face, f64)>,
    /// Whether the primary is the font the scene names, not a stand-in.
    pub named: bool,
}

/// A font at one weight.
pub struct Face {
    data: Arc<Vec<u8>>,
    pub shaper: harfrust::Font,
    pub location: Location,
    pub units_per_em: f64,
    /// Above and below the baseline and between lines, all positive, in font units.
    pub ascent: f64,
    pub descent: f64,
    pub gap: f64,
}

impl Face {
    fn new(data: Arc<Vec<u8>>, weight: f64) -> Option<Face> {
        let font = FontRef::new(&data).ok()?;
        let hhea = font.hhea().ok()?;
        let mut line = [hhea.ascender(), hhea.descender(), hhea.line_gap()].map(|v| f64::from(v.to_i16()));
        if let Ok(os2) = font.os2() {
            let asked = os2.fs_selection().contains(SelectionFlags::USE_TYPO_METRICS);
            if asked || (line[0] == 0.0 && line[1] == 0.0) {
                line = [os2.s_typo_ascender(), os2.s_typo_descender(), os2.s_typo_line_gap()].map(f64::from);
            }
        }
        // Both clamp the weight to what the font has.
        let location = font.axes().location([("wght", weight as f32)]);
        let source: Arc<dyn AsRef<[u8]> + Send + Sync> = data.clone();
        let shaper = harfrust::Font::new(source, 0)?.instance_builder().variations([("wght", weight as f32)]).build();
        let units_per_em = f64::from(font.head().ok()?.units_per_em());
        Some(Face { shaper, location, units_per_em, ascent: line[0], descent: -line[1], gap: line[2], data })
    }

    pub fn font(&self) -> FontRef<'_> {
        FontRef::new(&self.data).expect("`new` has read it")
    }

    pub fn has(&self, c: char) -> bool {
        self.shaper.charmap().map_unicode(c).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resolve(font: serde_json::Value, text: &str) -> (Option<Faces>, Vec<String>) {
        let comp = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/comp"));
        let mut fonts = Fonts::open(&[comp.join("uploads"), comp.join("fonts")]).unwrap();
        let mut found = vec![];
        let faces = fonts.resolve("e", &serde_json::from_value(font).unwrap(), text, comp, &mut found);
        (faces, found.into_iter().map(|d| d.code).collect())
    }

    #[test]
    fn a_name_nobody_has_is_drawn_with_a_stand_in_and_said() {
        let (faces, codes) = resolve(json!({"family_guess": "sans-serif"}), "a");
        assert!(!faces.unwrap().named);
        assert_eq!(codes, [STAND_IN_FONT.id]);
        let (faces, codes) = resolve(json!({"family_guess": "josefin slab", "source": "bundled"}), "a");
        assert!(faces.unwrap().named && codes.is_empty());
    }

    #[test]
    fn an_uploaded_font_that_is_gone_stops_the_render() {
        let (faces, codes) = resolve(json!({"family_guess": "House Sans", "source": "uploaded"}), "a");
        assert!(faces.is_none());
        assert_eq!(codes, [MISSING_FONT.id]);
        assert!(Fonts::open(&[]).unwrap().find("Inter", 400.0).is_none());
    }

    #[test]
    fn a_folder_without_a_list_is_refused() {
        assert!(Fonts::open(&[PathBuf::from(env!("CARGO_MANIFEST_DIR"))]).is_err());
    }
}
