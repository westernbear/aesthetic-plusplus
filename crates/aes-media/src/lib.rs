//! Screen text and video files. Text is laid out with parley and drawn with vello_cpu
//! over the graded frame. Korean uses keep-all: lines break between words, never inside one.
//! Video goes to an ffmpeg child process.

use aes_assets::{Kind, Registry};
use aes_ir::{RevealStyle, RevealUnit, TextAlign, TextOverlay};
use parley::fontique::Blob;
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontWeight, LayoutContext, LineHeight, PositionedLayoutItem,
    StyleProperty, WordBreak,
};
use skrifa::{FontRef, MetadataProvider, instance::LocationRef, instance::Size};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use vello_cpu::kurbo::{Affine, Rect};
use vello_cpu::peniko::color::{AlphaColor, Srgb};
use vello_cpu::{Glyph, Pixmap, RenderContext, Resources};

/// RGBA f32, row-major, premultiplied: what a pixel's samples average to where only some hit
/// anything. Scene-linear ACEScg before `grade`, display sRGB after it.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub size: [u32; 2],
    pub pixels: Vec<[f32; 4]>,
}

/// A premultiplied pixel with its color undimmed by alpha, as image files hold it.
pub fn straight([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    if a > 0.0 { [r / a, g / a, b / a, a] } else { [0.0; 4] }
}

/// An overlay laid out on a frame of `size`, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// One box per `per.units(&overlay.text)`, in that order: x, y, width, height.
    pub units: Vec<[f32; 4]>,
    pub bounds: [f32; 4],
}

pub fn layout(overlay: &TextOverlay, per: RevealUnit, assets: &Registry, size: [u32; 2]) -> io::Result<Layout> {
    let set = Set::new(overlay, assets, size)?;
    Ok(Layout { units: set.units(&overlay.text, per).into_iter().map(|(_, b)| b).collect(), bounds: set.bounds })
}

/// A laid-out overlay: parley's lines placed in the frame.
struct Set {
    layout: parley::Layout<()>,
    font: vello_cpu::peniko::FontData,
    /// Where the layout's origin sits in the frame.
    origin: [f32; 2],
    bounds: [f32; 4],
    font_size: f32,
}

/// One cluster: its text's first byte, its box in the frame, and its glyphs at frame
/// positions.
struct Placed {
    start: usize,
    rect: [f32; 4],
    glyphs: Vec<Glyph>,
}

impl Set {
    fn new(overlay: &TextOverlay, assets: &Registry, size: [u32; 2]) -> io::Result<Set> {
        let bytes = assets.file(&overlay.font.0, Kind::Font)?;
        let face = FontRef::new(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        let metrics = face.metrics(Size::unscaled(), LocationRef::default());
        let cap = metrics.cap_height.filter(|c| *c > 0.0).unwrap_or(0.7 * f32::from(metrics.units_per_em));
        let (w, h) = (size[0] as f32, size[1] as f32);
        let font_size = overlay.size as f32 * h * f32::from(metrics.units_per_em) / cap;
        let mut fonts = FontContext::new();
        let data = Blob::new(Arc::new(bytes));
        let families = fonts.collection.register_fonts(data.clone(), None);
        let family =
            families.first().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no font in the file"))?.0;
        let name = fonts.collection.family_name(family).unwrap_or_default().to_owned();
        let mut layouts = LayoutContext::new();
        let mut builder = layouts.ranged_builder(&mut fonts, &overlay.text, 1.0, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named(&name)));
        builder.push_default(StyleProperty::FontSize(font_size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(overlay.weight as f32)));
        builder.push_default(StyleProperty::LetterSpacing(overlay.tracking as f32 * font_size));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(overlay.line_height as f32)));
        builder.push_default(StyleProperty::WordBreak(WordBreak::KeepAll));
        let mut layout = builder.build(&overlay.text);
        layout.break_all_lines(Some(overlay.max_width as f32 * w));
        let align = match overlay.align {
            TextAlign::Start => Alignment::Start,
            TextAlign::Center => Alignment::Center,
            TextAlign::End => Alignment::End,
        };
        layout.set_alignment(align, AlignmentOptions::default());
        let (bw, bh) = (layout.width(), layout.height());
        let (point, anchor) = overlay.slot.anchor();
        let origin = [point[0] as f32 * w - anchor[0] as f32 * bw, point[1] as f32 * h - anchor[1] as f32 * bh];
        let font = vello_cpu::peniko::FontData::new(data, 0);
        Ok(Set { layout, font, origin, bounds: [origin[0], origin[1], bw, bh], font_size })
    }

    /// Each unit's byte range in `text` and its box: the union of its clusters' boxes.
    fn units(&self, text: &str, per: RevealUnit) -> Vec<(std::ops::Range<usize>, [f32; 4])> {
        per.units(text)
            .iter()
            .map(|u| {
                let range = span(text, u);
                let b = self.clusters().filter(|c| range.contains(&c.start)).map(|c| c.rect).reduce(union);
                (range, b.unwrap_or_default())
            })
            .collect()
    }

    // ponytail: left-to-right runs only; Korean and Latin need nothing else.
    fn clusters(&self) -> impl Iterator<Item = Placed> + '_ {
        self.layout.lines().flat_map(move |line| {
            let m = line.metrics();
            let (top, height) = (m.block_min_coord, m.block_max_coord - m.block_min_coord);
            line.items().flat_map(move |item| {
                let PositionedLayoutItem::GlyphRun(run) = item else { return vec![] };
                let (mut x, baseline) = (run.offset(), run.baseline());
                let mut out = vec![];
                for cluster in run.run().visual_clusters() {
                    let at = [self.origin[0] + x, self.origin[1]];
                    let glyphs = cluster
                        .glyphs()
                        .scan(0.0, |pen, g| {
                            let placed = Glyph { id: g.id, x: at[0] + *pen + g.x, y: at[1] + baseline + g.y };
                            *pen += g.advance;
                            Some(placed)
                        })
                        .collect();
                    let rect = [at[0], self.origin[1] + top, cluster.advance(), height];
                    out.push(Placed { start: cluster.text_range().start, rect, glyphs });
                    x += cluster.advance();
                }
                out
            })
        })
    }
}

/// The byte range of `part`, a slice of `text`.
fn span(text: &str, part: &str) -> std::ops::Range<usize> {
    let start = part.as_ptr() as usize - text.as_ptr() as usize;
    start..start + part.len()
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

/// An overlay at one instant. `revealed[i]` is the progress (0..1) of `per.units(&text)[i]`;
/// an overlay no reveal drives is all lines at 1.0.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayState {
    pub opacity: f64,
    pub per: RevealUnit,
    pub style: RevealStyle,
    pub revealed: Vec<f64>,
}

/// How far a Rise unit travels up into place, in ems.
const RISE: f32 = 0.35;

/// Draws each overlay in its state onto a graded (display) image.
pub fn draw(image: &mut Image, overlays: &[(&TextOverlay, &OverlayState)], assets: &Registry) -> io::Result<()> {
    let [w, h] = image.size.map(|s| s as u16);
    let mut ctx = RenderContext::new(w, h);
    let mut resources = Resources::new();
    for (overlay, state) in overlays {
        let set = Set::new(overlay, assets, image.size)?;
        let units = set.units(&overlay.text, state.per);
        let [r, g, b] = overlay.color.0.map(|c| c as f32);
        for cluster in set.clusters() {
            // Clusters outside every unit (spaces) have nothing to draw.
            let Some(unit) = units.iter().position(|(r, _)| r.contains(&cluster.start)) else { continue };
            let p = state.revealed.get(unit).copied().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
            let (alpha, rise, wipe) = match state.style {
                RevealStyle::Fade => (p, 0.0, 1.0),
                RevealStyle::Rise => (p, (1.0 - p) * RISE * set.font_size, 1.0),
                RevealStyle::Wipe => (1.0, 0.0, p),
            };
            let alpha = alpha * state.opacity.clamp(0.0, 1.0) as f32;
            if alpha <= 0.0 || wipe <= 0.0 {
                continue;
            }
            let [x, y, uw, uh] = units[unit].1;
            ctx.push_clip_rect(&Rect::new(x.into(), y.into(), (x + uw * wipe).into(), (y + uh + rise).into()));
            ctx.set_transform(Affine::translate((0.0, f64::from(rise))));
            ctx.set_paint(AlphaColor::<Srgb>::new([r, g, b, alpha]));
            ctx.glyph_run(&mut resources, &set.font)
                .font_size(set.font_size)
                .hint(false)
                .fill_glyphs(cluster.glyphs.into_iter())
                .map_err(|e| io::Error::other(format!("{e:?}")))?;
            ctx.reset_transform();
            ctx.pop_clip();
        }
    }
    ctx.flush();
    let mut layer = Pixmap::new(w, h);
    ctx.render(&mut layer, &mut resources);
    for (dst, src) in image.pixels.iter_mut().zip(layer.data()) {
        let a = f32::from(src.a) / 255.0;
        let s = [src.r, src.g, src.b].map(|c| f32::from(c) / 255.0);
        for k in 0..3 {
            dst[k] = s[k] + dst[k] * (1.0 - a);
        }
        dst[3] = a + dst[3] * (1.0 - a);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// With alpha. `-c:v prores_ks -profile:v 4444 -pix_fmt yuva444p10le`
    ProRes4444,
    /// No alpha: what is transparent lies over black. `-c:v libx264 -pix_fmt yuv420p -crf 18`
    H264,
    /// The same on an NVIDIA GPU, where `nvenc` finds one. `-c:v h264_nvenc`
    H264Nvenc,
}

/// Whether ffmpeg encodes H.264 on a GPU here, found by encoding one small frame.
pub fn nvenc() -> bool {
    Command::new("ffmpeg")
        .args(["-loglevel", "quiet", "-f", "lavfi", "-i", "color=size=256x256", "-frames:v", "1"])
        .args(["-c:v", "h264_nvenc", "-f", "null", "-"])
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// One audio clip mixed into an encoded video by ffmpeg `-filter_complex`.
#[derive(Debug, Clone)]
pub struct AudioInput {
    pub path: PathBuf,
    /// Timeline start time in seconds.
    pub start_sec: f64,
    /// Trim start inside the source audio file, in seconds.
    pub trim_start: f64,
    /// Optional trim end inside the source audio file, in seconds.
    pub trim_end: Option<f64>,
    /// Linear volume multiplier (1.0 = unity).
    pub volume: f64,
    /// Fade-in duration in seconds.
    pub fade_in: f64,
    /// Fade-out duration in seconds.
    pub fade_out: f64,
    /// Repeat source audio to fill the video duration.
    pub loop_audio: bool,
}

/// Raw frames on ffmpeg's stdin. The video is `<name>.part.<extension>` until
/// `finish`, so a file under its own name is whole.
// ponytail: the ffmpeg CLI keeps codec licensing out of the binary; review it before shipping a product.
pub struct Encoder {
    child: Child,
    codec: Codec,
    path: PathBuf,
    part: PathBuf,
}

impl Encoder {
    /// Of frames that `push` takes.
    pub fn start(path: &Path, codec: Codec, fps: f64, size: [u32; 2]) -> io::Result<Self> {
        Self::open_with_audio(path, codec, fps, size, "gbrapf32le", 0.0, &[])
    }

    /// Of frames that `push` takes, with mixed audio clips muxed in.
    pub fn start_with_audio(
        path: &Path,
        codec: Codec,
        fps: f64,
        size: [u32; 2],
        duration_sec: f64,
        audio: &[AudioInput],
    ) -> io::Result<Self> {
        Self::open_with_audio(path, codec, fps, size, "gbrapf32le", duration_sec, audio)
    }

    /// Of frames that `push_bytes` takes.
    pub fn start_bytes(path: &Path, codec: Codec, fps: f64, size: [u32; 2]) -> io::Result<Self> {
        Self::open_with_audio(path, codec, fps, size, "rgb0", 0.0, &[])
    }

    /// Of frames that `push_bytes` takes, with mixed audio clips muxed in.
    pub fn start_bytes_with_audio(
        path: &Path,
        codec: Codec,
        fps: f64,
        size: [u32; 2],
        duration_sec: f64,
        audio: &[AudioInput],
    ) -> io::Result<Self> {
        Self::open_with_audio(path, codec, fps, size, "rgb0", duration_sec, audio)
    }

    fn open_with_audio(
        path: &Path,
        codec: Codec,
        fps: f64,
        size: [u32; 2],
        pixels: &str,
        duration_sec: f64,
        audio: &[AudioInput],
    ) -> io::Result<Self> {
        let codec_args: &[&str] = match codec {
            Codec::ProRes4444 => &["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le"],
            Codec::H264 => &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "18"],
            // Without a bit rate of 0, NVENC holds 2 Mbit/s whatever the quality asked for.
            Codec::H264Nvenc => &["-c:v", "h264_nvenc", "-pix_fmt", "yuv420p", "-rc", "vbr", "-cq", "19", "-b:v", "0"],
        };
        let extension = path.extension().unwrap_or_default().display();
        let part = path.with_extension(format!("part.{extension}"));
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-y", "-loglevel", "error", "-nostats", "-f", "rawvideo", "-pix_fmt", pixels]).args([
            "-s",
            &format!("{}x{}", size[0], size[1]),
            "-r",
            &fps.to_string(),
            "-i",
            "-",
        ]);

        if !audio.is_empty() {
            let dur = duration_sec.max(0.05);
            let mut chains = Vec::with_capacity(audio.len() + 1);
            let mut labels = Vec::with_capacity(audio.len());
            for (i, clip) in audio.iter().enumerate() {
                let idx = i + 1;
                cmd.args([
                    "-protocol_whitelist",
                    "file",
                    "-format_whitelist",
                    "wav,mp3,aac,ogg,flac,m4a,mov,mp4,matroska,webm,aiff,caf,opus",
                ]);
                if clip.loop_audio {
                    cmd.args(["-stream_loop", "-1"]);
                }
                cmd.arg("-i").arg(&clip.path);

                let mut steps = vec![];
                if let Some(end) = clip.trim_end
                    && end > clip.trim_start
                {
                    steps.push(format!("atrim=start={:.6}:end={:.6}", clip.trim_start.max(0.0), end));
                } else if clip.trim_start > 0.0 {
                    steps.push(format!("atrim=start={:.6}", clip.trim_start));
                }
                steps.push("asetpts=PTS-STARTPTS".to_string());
                steps.push("aresample=48000,aformat=channel_layouts=stereo".to_string());
                if clip.fade_in > 0.0 {
                    steps.push(format!("afade=t=in:st=0:d={:.6}", clip.fade_in));
                }
                if clip.fade_out > 0.0 {
                    let clip_len = clip
                        .trim_end
                        .map(|e| (e - clip.trim_start).max(0.0))
                        .unwrap_or_else(|| (dur - clip.start_sec).max(0.0));
                    let st = (clip_len - clip.fade_out).max(0.0);
                    steps.push(format!("afade=t=out:st={st:.6}:d={:.6}", clip.fade_out));
                }
                if (clip.volume - 1.0).abs() > 1e-6 {
                    steps.push(format!("volume={:.6}", clip.volume.max(0.0)));
                }
                if clip.start_sec > 0.0 {
                    let ms = (clip.start_sec * 1000.0).round() as u64;
                    if ms > 0 {
                        steps.push(format!("adelay={ms}:all=1"));
                    }
                }
                let lbl = format!("[a{idx}]");
                chains.push(format!("[{idx}:a]{}{lbl}", steps.join(",")));
                labels.push(lbl);
            }
            if labels.len() == 1 {
                chains
                    .push(format!("{}apad=whole_dur={dur:.6},atrim=0:{dur:.6},asetpts=PTS-STARTPTS[aout]", labels[0]));
            } else {
                chains.push(format!(
                    "{}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,apad=whole_dur={dur:.6},atrim=0:{dur:.6},asetpts=PTS-STARTPTS[aout]",
                    labels.concat(),
                    labels.len()
                ));
            }
            let audio_codec: &[&str] = match codec {
                Codec::ProRes4444 => &["-c:a", "pcm_s24le"],
                Codec::H264 | Codec::H264Nvenc => &["-c:a", "aac", "-b:a", "192k"],
            };
            cmd.args(["-filter_complex", &chains.join(";")])
                .args(["-map", "0:v:0", "-map", "[aout]"])
                // Display sRGB in, BT.709 out, tagged so players decode it the same way.
                .args(["-vf", "scale=out_color_matrix=bt709"])
                .args(["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709"])
                .args(codec_args)
                .args(audio_codec)
                .arg(&part);
        } else {
            // Display sRGB in, BT.709 out, tagged so players decode it the same way.
            cmd.args(["-vf", "scale=out_color_matrix=bt709"])
                .args(["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709"])
                .args(codec_args)
                .arg(&part);
        }

        let child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("ffmpeg: {e}")))?;
        Ok(Encoder { child, codec, path: path.to_owned(), part })
    }

    pub fn push(&mut self, frame: &Image) -> io::Result<()> {
        // gbrapf32le is planar: every G, then every B, R and A.
        let mut planes = Vec::with_capacity(frame.pixels.len() * 16);
        let pixels: Vec<[f32; 4]> = match self.codec {
            Codec::ProRes4444 => frame.pixels.iter().map(|p| straight(*p)).collect(),
            Codec::H264 | Codec::H264Nvenc => frame.pixels.clone(),
        };
        for channel in [1, 2, 0, 3] {
            for p in &pixels {
                planes.extend_from_slice(&p[channel].to_le_bytes());
            }
        }
        self.send(&planes)
    }

    /// Opaque pixels, row by row, four bytes each: red, green, blue and one that is not read.
    pub fn push_bytes(&mut self, frame: &[u8]) -> io::Result<()> {
        self.send(frame)
    }

    fn send(&mut self, raw: &[u8]) -> io::Result<()> {
        let sent = self.child.stdin.as_mut().expect("stdin is piped until the end").write_all(raw);
        // ffmpeg stops reading when it fails, and says why.
        sent.or_else(|e| self.end().and(Err(e)))
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.end()?;
        std::fs::rename(&self.part, &self.path)
    }

    fn end(&mut self) -> io::Result<()> {
        drop(self.child.stdin.take());
        let status = self.child.wait()?;
        if status.success() {
            return Ok(());
        }
        let mut err = String::new();
        if let Some(mut stderr) = self.child.stderr.take() {
            stderr.read_to_string(&mut err)?;
        }
        Err(io::Error::other(format!("ffmpeg {status}: {}", err.trim())))
    }
}

/// What `finish` has not named is not whole.
impl Drop for Encoder {
    fn drop(&mut self) {
        // Not `kill`: `ffmpeg` may be a launcher (Chocolatey's is) whose own child would live on
        // and hold the file, which Windows then does not delete. Without frames it soon ends.
        drop(self.child.stdin.take());
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.part);
    }
}
