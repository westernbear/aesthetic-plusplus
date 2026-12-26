use aes_assets::{Asset, Kind, License, Registry};
use aes_ir::{DisplayRgb, FontKey, NodeId, RevealStyle, RevealUnit, Slot, TextAlign, TextOverlay};
use aesthetic_plusplus_media::{AudioInput, Codec, Encoder, Image, OverlayState, draw, layout};

fn registry() -> Registry {
    let root = std::env::temp_dir().join(format!("aes-media-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut reg = Registry::open(&root).unwrap();
    let font =
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/fonts/NotoSansKR-Bold-subset.ttf")).unwrap();
    let ofl = License::Ofl { credit: "Copyright 2014-2021 Adobe".into() };
    reg.ingest("Pretendard", &font, Asset { kind: Kind::Font, license: ofl, source: "fixture".into(), parts: vec![] })
        .unwrap();
    reg
}

fn overlay(text: &str, slot: Slot, max_width: f64) -> TextOverlay {
    TextOverlay {
        id: NodeId("t".into()),
        text: text.into(),
        font: FontKey("Pretendard".into()),
        weight: 700,
        size: 0.05,
        tracking: 0.0,
        line_height: 1.3,
        color: DisplayRgb([1.0, 1.0, 1.0]),
        slot,
        max_width,
        align: TextAlign::Start,
    }
}

const SIZE: [u32; 2] = [640, 360];

fn black() -> Image {
    Image { size: SIZE, pixels: vec![[0.0, 0.0, 0.0, 1.0]; (SIZE[0] * SIZE[1]) as usize] }
}

fn state(style: RevealStyle, per: RevealUnit, n: usize, p: f64) -> OverlayState {
    OverlayState { opacity: 1.0, per, style, revealed: vec![p; n] }
}

/// Bright pixels' bounding box: x0, y0, x1, y1.
fn ink(image: &Image) -> Option<[u32; 4]> {
    let mut b: Option<[u32; 4]> = None;
    for (i, p) in image.pixels.iter().enumerate() {
        if p[0] > 0.5 {
            let (x, y) = (i as u32 % image.size[0], i as u32 / image.size[0]);
            b = Some(b.map_or([x, y, x, y], |b| [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]));
        }
    }
    b
}

#[test]
fn korean_wraps_between_words_never_inside_one() {
    let text = "손에 쥐는 순간, 달라집니다 초슬림 하드 케이스";
    let o = overlay(text, Slot::Center, 0.3);
    let words = layout(&o, RevealUnit::Word, &registry(), SIZE).unwrap();
    let chars = layout(&o, RevealUnit::Char, &registry(), SIZE).unwrap();
    let mut rows: Vec<f32> = words.units.iter().map(|b| b[1]).collect();
    rows.dedup();
    assert!(rows.len() >= 2, "the text should wrap: {:?}", words.units);
    // Every syllable of a word sits on that word's line.
    let mut c = chars.units.iter();
    for (word, b) in RevealUnit::Word.units(text).iter().zip(&words.units) {
        for _ in word.chars() {
            assert_eq!(c.next().unwrap()[1], b[1], "`{word}` is split across lines");
        }
    }
}

#[test]
fn a_top_left_overlay_starts_at_the_title_safe_corner() {
    let l = layout(&overlay("BRAND", Slot::TopLeft, 0.8), RevealUnit::Line, &registry(), SIZE).unwrap();
    assert_eq!([l.bounds[0], l.bounds[1]], [0.05 * 640.0, 0.05 * 360.0]);
    assert_eq!(l.units.len(), 1);
}

#[test]
fn fade_draws_nothing_at_zero_and_stays_in_the_bounds_at_one() {
    let o = overlay("하드 케이스", Slot::Center, 0.8);
    let reg = registry();
    let mut image = black();
    draw(&mut image, &[(&o, &state(RevealStyle::Fade, RevealUnit::Word, 2, 0.0))], &reg).unwrap();
    assert_eq!(ink(&image), None);
    draw(&mut image, &[(&o, &state(RevealStyle::Fade, RevealUnit::Word, 2, 1.0))], &reg).unwrap();
    let b = layout(&o, RevealUnit::Word, &reg, SIZE).unwrap().bounds;
    let [x0, y0, x1, y1] = ink(&image).expect("text was drawn");
    assert!(x0 as f32 >= b[0] && y0 as f32 >= b[1] && x1 as f32 <= b[0] + b[2] && y1 as f32 <= b[1] + b[3]);
}

#[test]
fn a_half_wipe_shows_only_the_left_of_each_unit() {
    let o = overlay("HHHH", Slot::Center, 0.8);
    let reg = registry();
    let mut image = black();
    draw(&mut image, &[(&o, &state(RevealStyle::Wipe, RevealUnit::Line, 1, 0.5))], &reg).unwrap();
    let unit = layout(&o, RevealUnit::Line, &reg, SIZE).unwrap().units[0];
    let x1 = ink(&image).unwrap()[2] as f32;
    assert!(x1 <= unit[0] + unit[2] * 0.5 + 1.0 && x1 > unit[0] + unit[2] * 0.3, "{x1} in {unit:?}");
}

#[test]
fn encoded_frames_decode_to_the_same_count_and_color() {
    let path = std::env::temp_dir().join(format!("aes-media-{}.mp4", std::process::id()));
    let mut enc = Encoder::start(&path, Codec::H264, 30.0, [64, 48]).unwrap();
    let gray = Image { size: [64, 48], pixels: vec![[0.5, 0.5, 0.5, 1.0]; 64 * 48] };
    for _ in 0..3 {
        enc.push(&gray).unwrap();
    }
    enc.finish().unwrap();
    let out = std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-i"])
        .arg(&path)
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .output()
        .unwrap();
    assert_eq!(out.stdout.len(), 3 * 64 * 48);
    let mean = out.stdout.iter().map(|&v| f64::from(v)).sum::<f64>() / out.stdout.len() as f64;
    assert!((mean - 127.5).abs() < 3.0, "{mean}");
}

#[test]
fn prores_holds_straight_alpha_and_h264_lies_over_black() {
    // Half-covered light gray, premultiplied.
    let half = Image { size: [64, 48], pixels: vec![[0.4, 0.4, 0.4, 0.5]; 64 * 48] };
    for (codec, name, want) in [(Codec::ProRes4444, "mov", [204, 128]), (Codec::H264, "mp4", [102, 255])] {
        let path = std::env::temp_dir().join(format!("aes-media-alpha-{}.{name}", std::process::id()));
        let mut enc = Encoder::start(&path, codec, 30.0, half.size).unwrap();
        enc.push(&half).unwrap();
        enc.finish().unwrap();
        let out = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-i"])
            .arg(&path)
            .args(["-f", "rawvideo", "-pix_fmt", "ya8", "-"])
            .output()
            .unwrap();
        let got = [out.stdout[0], out.stdout[1]];
        assert!(got.iter().zip(want).all(|(a, b): (&u8, i32)| (i32::from(*a) - b).abs() <= 3), "{name}: {got:?}");
    }
}

#[test]
fn a_video_has_its_name_only_once_it_is_whole_and_ffmpegs_own_words_when_it_fails() {
    let dir = std::env::temp_dir().join(format!("aes-media-whole-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shot.mp4");
    let gray = |size: [u32; 2]| Image { size, pixels: vec![[0.5, 0.5, 0.5, 1.0]; (size[0] * size[1]) as usize] };
    let mut enc = Encoder::start(&path, Codec::H264, 30.0, [64, 48]).unwrap();
    enc.push(&gray([64, 48])).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!path.exists());
    enc.finish().unwrap();
    assert!(path.exists());
    // H.264 at 4:2:0 has no odd sizes; the frames fill the pipe after ffmpeg has quit.
    let mut odd = Encoder::start(&dir.join("odd.mp4"), Codec::H264, 30.0, [321, 201]).unwrap();
    let failed = (0..50).find_map(|_| odd.push(&gray([321, 201])).err()).expect("libx264 refuses odd sizes");
    assert!(failed.to_string().contains("divisible"), "{failed}");
    let mut abandoned = Encoder::start(&dir.join("abandoned.mp4"), Codec::H264, 30.0, [64, 48]).unwrap();
    abandoned.push(&gray([64, 48])).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop((odd, abandoned));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only the whole video is left");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_video_of_bytes_keeps_their_colors_and_a_rate_that_is_not_whole() {
    let path = std::env::temp_dir().join(format!("aes-media-bytes-{}.mp4", std::process::id()));
    let mut enc = Encoder::start_bytes(&path, Codec::H264, 29.97, [64, 48]).unwrap();
    for _ in 0..3 {
        enc.push_bytes(&[200, 40, 90, 255].repeat(64 * 48)).unwrap();
    }
    enc.finish().unwrap();
    let out = std::process::Command::new("ffmpeg")
        .arg("-i")
        .arg(&path)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&out.stderr);
    assert!(told.contains("29.97 fps"), "{told}");
    assert_eq!(out.stdout.len(), 3 * 64 * 48 * 3);
    assert!(
        out.stdout.chunks(3).all(|p| p.iter().zip([200u8, 40, 90]).all(|(a, b)| a.abs_diff(b) <= 4)),
        "{:?}",
        &out.stdout[..3]
    );
    // libx264 writes down how it was asked to encode.
    let file = std::fs::read(&path).unwrap();
    assert!(file.windows(8).any(|w| w == b"crf=18.0"), "the quality of Keepframe's own videos");
}

#[test]
fn audio_clips_mix_and_mux_into_mp4() {
    let dir = std::env::temp_dir().join(format!("aes-media-audio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav1 = dir.join("bgm.wav");
    let wav2 = dir.join("sfx.wav");
    for (freq, dur, out) in [(440, "1", &wav1), (880, "0.3", &wav2)] {
        let status = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", &format!("sine=frequency={freq}:duration={dur}")])
            .arg(out)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let video = dir.join("muxed.mp4");
    let audio = vec![
        AudioInput {
            path: wav1,
            start_sec: 0.0,
            trim_start: 0.0,
            trim_end: None,
            volume: 0.8,
            fade_in: 0.1,
            fade_out: 0.1,
            loop_audio: false,
        },
        AudioInput {
            path: wav2,
            start_sec: 0.25,
            trim_start: 0.0,
            trim_end: None,
            volume: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            loop_audio: false,
        },
    ];
    let mut enc = Encoder::start_bytes_with_audio(&video, Codec::H264, 30.0, [64, 48], 0.5, &audio).unwrap();
    for _ in 0..15 {
        enc.push_bytes(&[40, 80, 180, 255].repeat(64 * 48)).unwrap();
    }
    enc.finish().unwrap();

    let probe = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type,codec_name", "-of", "csv=p=0"])
        .arg(&video)
        .output()
        .unwrap();
    assert!(probe.status.success());
    let streams = String::from_utf8_lossy(&probe.stdout);
    assert!(streams.contains("h264,video") || streams.contains("video"), "{streams}");
    assert!(streams.contains("aac,audio") || streams.contains("audio"), "{streams}");
    let _ = std::fs::remove_dir_all(&dir);
}
