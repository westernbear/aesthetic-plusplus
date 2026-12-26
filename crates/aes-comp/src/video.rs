//! What moves inside a scene's layers: the frames of its clips, decoded by ffmpeg in the order
//! they play, and of its models.

use crate::Stage;
use crate::eval::source_frame;
use crate::picture::Picture;
use crate::scene::Prop;
use aes_render::Tracer;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::thread::JoinHandle;
use vello_cpu::Pixmap;

/// Whose picture it is: an element by its place in the scene, or the background.
pub(crate) type Layer = Option<usize>;

/// A clip where a scene plays it.
pub(crate) struct Playing {
    pub layer: Layer,
    pub file: PathBuf,
    pub rate: f64,
}

/// What the clips and models of a scene show on one frame (plus per-shot pictures for multi-shot timelines).
#[derive(Default)]
pub struct Pictures {
    pub(crate) layers: BTreeMap<Layer, Arc<Picture>>,
    pub(crate) shots: BTreeMap<usize, Pictures>,
}

/// Reads the clips of a scene and traces its models. Frames asked for in order are decoded once.
pub struct Reel<'a> {
    stage: &'a Stage,
    clips: BTreeMap<Layer, Clip>,
    models: BTreeMap<usize, Turned<'a>>,
    shots: Vec<Reel<'a>>,
}

/// A model, and how it looks at the last `rx` and `ry` it was traced at.
struct Turned<'a> {
    tracer: Tracer<'a>,
    last: Option<([f64; 2], Arc<Picture>)>,
}

impl<'a> Reel<'a> {
    pub fn new(stage: &'a Stage) -> Reel<'a> {
        let shots = stage.shots.iter().map(|s| Reel::new(&s.stage)).collect();
        Reel { stage, clips: BTreeMap::new(), models: BTreeMap::new(), shots }
    }

    /// What `Stage::draw` needs besides the stage to draw frame `f`.
    pub fn at(&mut self, f: f64) -> io::Result<Pictures> {
        let mut pictures = Pictures::default();
        if !self.shots.is_empty() {
            for (si, local_f) in self.stage.active_shots(f) {
                pictures.shots.insert(si, self.shots[si].at(local_f)?);
            }
            return Ok(pictures);
        }
        for playing in &self.stage.playing {
            let element = playing.layer.map(|id| self.stage.element_by_layer(id));
            if element.is_some_and(|e| !e.shows(f)) {
                continue;
            }
            let start = element.map_or(0, |e| e.visible[0]);
            let n = source_frame(f - start as f64, playing.rate);
            // ponytail: going back decodes from the start; seek if clips get long enough to feel it.
            let named = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", playing.file.display()));
            if self.clips.get(&playing.layer).is_none_or(|clip| clip.next > n + 1) {
                self.clips.insert(playing.layer, Clip::open(&playing.file).map_err(named)?);
            }
            let clip = self.clips.get_mut(&playing.layer).expect("inserted above");
            pictures.layers.insert(playing.layer, clip.at(n).map_err(named)?);
        }
        for model in &self.stage.models {
            let e = self.stage.element_by_layer(model.layer);
            if !e.shows(f) {
                continue;
            }
            let gpu = self.stage.gpu()?;
            let turned = match self.models.entry(model.layer) {
                Entry::Occupied(turned) => turned.into_mut(),
                Entry::Vacant(new) => new.insert(Turned { tracer: model.tracer(gpu)?, last: None }),
            };
            let turn = [e.prop(Prop::Rx, f), e.prop(Prop::Ry, f)];
            let picture = match &turned.last {
                Some((last, picture)) if !model.full_scene && *last == turn => picture.clone(),
                _ => model.at_with_gpu(gpu, &turned.tracer, f, self.stage.samples)?,
            };
            turned.last = Some((turn, picture.clone()));
            pictures.layers.insert(Some(model.layer), picture);
        }
        Ok(pictures)
    }
}

pub(crate) struct Clip {
    child: Child,
    out: BufReader<ChildStdout>,
    /// Collects what ffmpeg complains about. It ends with ffmpeg.
    said: Option<JoinHandle<String>>,
    /// The number of the frame that is read next.
    next: u64,
    last: Arc<Picture>,
}

impl Clip {
    /// Starts decoding, and reads the first frame.
    pub fn open(file: &Path) -> io::Result<Clip> {
        // ffmpeg's own VP8 and VP9 decoders drop the alpha that libvpx reads. WebM names its codec
        // near the start, in letters.
        let mut head = vec![];
        std::fs::File::open(file)?.take(1 << 16).read_to_end(&mut head)?;
        let has = |id: &[u8]| head.windows(id.len()).any(|w| w == id);
        let decoder: &[&str] = match () {
            () if has(b"V_VP9") => &["-c:v", "libvpx-vp9"],
            () if has(b"V_VP8") => &["-c:v", "libvpx"],
            () => &[],
        };
        // Keepframe's clips do not say which matrix their colors went through. It is the one
        // ffmpeg assumes at every size, BT.601. A PAM image says how large it is.
        let mut child = Command::new("ffmpeg")
            // A playlist in place of a clip would show files from outside the scene's folder.
            .args(["-loglevel", "error", "-nostdin", "-format_whitelist", "matroska,webm,mov,mp4"])
            .args(decoder)
            .arg("-i")
            .arg(file)
            .args(["-map", "0:v:0", "-fps_mode", "passthrough"])
            .args(["-f", "image2pipe", "-c:v", "pam", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("ffmpeg does not start: {e}")))?;
        let mut out = BufReader::new(child.stdout.take().expect("it is piped"));
        let mut complaints = child.stderr.take().expect("it is piped");
        let said = std::thread::spawn(move || {
            let mut said = vec![];
            _ = complaints.read_to_end(&mut said);
            String::from_utf8_lossy(&said).trim().to_owned()
        });
        let first = read(&mut out);
        let mut clip = Clip { child, out, said: Some(said), next: 1, last: Arc::new(Picture::new(Pixmap::new(1, 1))) };
        match first? {
            Some(first) => clip.last = Arc::new(first),
            None => {
                clip.whole()?;
                return Err(io::Error::new(io::ErrorKind::InvalidData, "ffmpeg finds no picture in it"));
            }
        }
        Ok(clip)
    }

    /// At the end of its pictures: an error if they ended because something is wrong with the
    /// file. ffmpeg's exit code does not tell.
    fn whole(&mut self) -> io::Result<()> {
        let said = self.said.take().map(|said| said.join().expect("reading does not panic")).unwrap_or_default();
        if said.is_empty() { Ok(()) } else { Err(io::Error::new(io::ErrorKind::InvalidData, said)) }
    }

    /// Frame `n`, not before the last one read; the clip's last frame past its end.
    fn at(&mut self, n: u64) -> io::Result<Arc<Picture>> {
        while self.next <= n {
            let Some(picture) = read(&mut self.out)? else {
                self.whole()?;
                break;
            };
            self.last = Arc::new(picture);
            self.next += 1;
        }
        Ok(self.last.clone())
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        // It may have ended by itself.
        _ = self.child.kill();
        _ = self.child.wait();
    }
}

/// One PAM image, or nothing at the end.
fn read(from: &mut impl BufRead) -> io::Result<Option<Picture>> {
    let mut size = [0u16; 2];
    loop {
        let mut line = String::new();
        if from.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let side = |v: &str| v.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a frame is too large"));
        match line.trim_end().split_once(' ') {
            Some(("WIDTH", v)) => size[0] = side(v)?,
            Some(("HEIGHT", v)) => size[1] = side(v)?,
            None if line == "ENDHDR\n" => break,
            _ => {}
        }
    }
    let mut data = vec![0; usize::from(size[0]) * usize::from(size[1]) * 4];
    from.read_exact(&mut data)?;
    Ok(Some(Picture::straight(size, data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ffmpeg(args: &[&str], out: &Path) {
        let ran = Command::new("ffmpeg").args(["-y", "-loglevel", "error"]).args(args).arg(out).status();
        assert!(ran.unwrap().success());
    }

    #[test]
    fn a_clip_is_one_file_and_whole() {
        let dir = std::env::temp_dir().join(format!("aes-comp-clips-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bars = ["-f", "lavfi", "-i", "testsrc=s=160x90:r=30:d=2"];
        let long = dir.join("long.webm");
        ffmpeg(&[&bars[..], &["-c:v", "libvpx-vp9", "-b:v", "200k"]].concat(), &long);
        // Past its end a clip holds its last frame.
        assert!(Clip::open(&long).unwrap().at(500).is_ok());

        // Cut off, it has no frame to show there.
        let bytes = std::fs::read(&long).unwrap();
        let cut = dir.join("cut.webm");
        std::fs::write(&cut, &bytes[..bytes.len() * 7 / 10]).unwrap();
        let mut clip = Clip::open(&cut).unwrap();
        assert!(clip.at(20).is_ok());
        let why = clip.at(59).err().expect("frame 59 is cut off").to_string();
        assert!(why.contains("prematurely"), "{why}");

        // A playlist would show files from anywhere on the machine.
        let elsewhere = dir.join("elsewhere.mp4");
        ffmpeg(&[&bars[..], &["-c:v", "mpeg4"]].concat(), &elsewhere);
        let list = dir.join("list.m3u8");
        let entry = format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n{}\n#EXT-X-ENDLIST\n", elsewhere.display());
        std::fs::write(&list, entry).unwrap();
        assert!(Clip::open(&list).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
