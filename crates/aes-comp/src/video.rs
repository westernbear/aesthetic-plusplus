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

/// Whose picture it is: an element by its place in the scene, or the background.
pub(crate) type Layer = Option<usize>;

/// A clip where a scene plays it.
pub(crate) struct Playing {
    pub layer: Layer,
    pub file: PathBuf,
    pub rate: f64,
}

/// What the clips and models of a scene show on one frame.
#[derive(Default)]
pub struct Pictures(pub(crate) BTreeMap<Layer, Arc<Picture>>);

/// Reads the clips of a scene and traces its models. Frames asked for in order are decoded once.
pub struct Reel<'a> {
    stage: &'a Stage,
    clips: BTreeMap<Layer, Clip>,
    models: BTreeMap<usize, Turned<'a>>,
}

/// A model, and how it looks at the last `rx` and `ry` it was traced at.
struct Turned<'a> {
    tracer: Tracer<'a>,
    last: Option<([f64; 2], Arc<Picture>)>,
}

impl<'a> Reel<'a> {
    pub fn new(stage: &'a Stage) -> Reel<'a> {
        Reel { stage, clips: BTreeMap::new(), models: BTreeMap::new() }
    }

    /// What `Stage::draw` needs besides the stage to draw frame `f`.
    pub fn at(&mut self, f: f64) -> io::Result<Pictures> {
        let mut pictures = Pictures::default();
        for playing in &self.stage.playing {
            let element = playing.layer.map(|i| &self.stage.scene().elements[i]);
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
            pictures.0.insert(playing.layer, clip.at(n).map_err(named)?);
        }
        for model in &self.stage.models {
            let e = &self.stage.scene().elements[model.layer];
            if !e.shows(f) {
                continue;
            }
            let turned = match self.models.entry(model.layer) {
                Entry::Occupied(turned) => turned.into_mut(),
                Entry::Vacant(new) => new.insert(Turned { tracer: model.tracer(self.stage.gpu()?)?, last: None }),
            };
            let turn = [e.prop(Prop::Rx, f), e.prop(Prop::Ry, f)];
            let picture = match &turned.last {
                Some((last, picture)) if *last == turn => picture.clone(),
                _ => model.at(&turned.tracer, f, self.stage.samples)?,
            };
            turned.last = Some((turn, picture.clone()));
            pictures.0.insert(Some(model.layer), picture);
        }
        Ok(pictures)
    }
}

pub(crate) struct Clip {
    child: Child,
    out: BufReader<ChildStdout>,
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
            .args(["-loglevel", "quiet", "-nostdin"])
            .args(decoder)
            .arg("-i")
            .arg(file)
            .args(["-map", "0:v:0", "-fps_mode", "passthrough"])
            .args(["-f", "image2pipe", "-c:v", "pam", "-pix_fmt", "rgba", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("ffmpeg does not start: {e}")))?;
        let mut out = BufReader::new(child.stdout.take().expect("it is piped"));
        let first = read(&mut out);
        let clip = |last| Clip { child, out, next: 1, last };
        match first? {
            Some(first) => Ok(clip(Arc::new(first))),
            None => Err(io::Error::new(io::ErrorKind::InvalidData, "ffmpeg finds no picture in it")),
        }
    }

    /// Frame `n`, not before the last one read; the clip's last frame past its end.
    fn at(&mut self, n: u64) -> io::Result<Arc<Picture>> {
        while self.next <= n {
            let Some(picture) = read(&mut self.out)? else { break };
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
