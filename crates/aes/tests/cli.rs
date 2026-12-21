//! The `aes` binary end to end, on a scene of primitives so no registry asset is needed.

use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("aes-cli-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A glass ball on a plastic pedestal, rising for a tenth of a second, as an IR file.
fn ir(at: &Path, resolution: (u32, u32)) -> PathBuf {
    let (w, h) = resolution;
    let src = format!(
        r##"
import aesthetic as ae
from aesthetic.units import cm, deg, s, ms

ped = ae.geo.round_box("ped", (cm(40), cm(10), cm(40)), material=ae.mat.plastic("#d0c8c0"))
ball = ae.place_on(ae.geo.sphere("ball", cm(6), material=ae.mat.glass()), ped)
scene = ae.scene(
    "main",
    nodes=[ped, ball],
    camera=ae.cam.shot("cam", target=ball),
    look=ae.presets.clean().replace(environment=ae.light.flat("#606060")),
    motion=ae.motion.rise("up", ball, by=cm(2), driver=ae.motion.ease(ms(100))),
    resolution=({w}, {h}),
    duration=ms(100),
)
"##
    );
    let scene = aes_dsl::compile(&src).unwrap_or_else(|e| panic!("{e:?}"));
    let path = at.join("scene.json");
    std::fs::write(&path, aes_ir::canonical_json(&scene)).unwrap();
    path
}

fn aes(args: &[&Path]) {
    let out = Command::new(env!("CARGO_BIN_EXE_aes")).args(args).output().unwrap();
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

#[test]
fn render_writes_four_draft_views_at_the_output_aspect() {
    let d = dir("drafts");
    let views = d.join("views");
    aes(&[
        Path::new("render"),
        &ir(&d, (1920, 1080)),
        Path::new("--out"),
        &views,
        Path::new("--assets"),
        &d.join("reg"),
    ]);
    for name in ["camera", "front", "side", "top"] {
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(views.join(format!("{name}.png"))).unwrap()));
        let info = decoder.read_info().unwrap();
        assert_eq!((info.info().width, info.info().height), (960, 540), "{name}");
    }
}

#[test]
fn export_writes_every_triangle_with_its_materials_and_the_camera() {
    let d = dir("export");
    let glb = d.join("scene.glb");
    let path = ir(&d, (1920, 1080));
    aes(&[Path::new("export"), &path, Path::new("--out"), &glb, Path::new("--assets"), &d.join("reg")]);
    let bytes = std::fs::read(&glb).unwrap();
    let mesh = aes_assets::read_glb(&bytes).unwrap();
    // The scene's own triangle count, resolved the same way.
    let scene =
        aes_ir::Scene::from_value(serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()).unwrap();
    let registry = aes_assets::Registry::open(&d.join("reg")).unwrap();
    let resolved = aes_scene::resolve(&scene, &registry, &mut vec![]).unwrap();
    let total: usize = resolved.shapes.values().map(|s| s.mesh.triangles.len()).sum();
    assert_eq!(mesh.triangles.len(), total);
    // Rest pose: the ball sits on the pedestal, whose top is 10 cm above its bottom.
    let top = mesh.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    let bottom = mesh.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    assert!((top - bottom - 0.22).abs() < 2e-3, "{}", top - bottom);
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    assert_eq!(json["cameras"][0]["type"], "perspective");
    assert!(json["extensionsUsed"].as_array().unwrap().iter().any(|e| e == "KHR_materials_transmission"));
}

#[test]
fn render_with_spp_encodes_one_traced_frame_per_frame_interval() {
    let d = dir("video");
    let video = d.join("shot.mp4");
    aes(&[
        Path::new("render"),
        &ir(&d, (64, 36)),
        Path::new("--out"),
        &video,
        Path::new("--spp"),
        Path::new("2"),
        Path::new("--assets"),
        &d.join("reg"),
    ]);
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames,width",
            "-of",
            "csv=p=0",
        ])
        .arg(&video)
        .output()
        .unwrap();
    // 0.1 s at 30 fps.
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "64,3");
}

#[test]
fn agent_directs_a_brief_through_the_messages_api_and_writes_each_take() {
    use std::io::{BufRead, BufReader, Read, Write};
    let d = dir("agent");
    let program = "import aesthetic as ae\nfrom aesthetic.units import cm\n\n\
        ped = ae.geo.round_box(\"ped\", (cm(40), cm(10), cm(40)))\n\
        ball = ae.place_on(ae.geo.sphere(\"ball\", cm(6)), ped)\n\
        scene = ae.scene(\"main\", nodes=[ped, ball], camera=ae.cam.shot(\"cam\", target=ball), \
        look=ae.presets.clean().replace(environment=ae.light.flat(\"#606060\")))\n";
    let reply = serde_json::json!({
        "content": [{"type": "text", "text": format!("```python\n{program}```")}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 50, "output_tokens": 5},
    })
    .to_string();
    // One Messages API call: the one turn the budget allows, and one take, so no judge.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
        }
        reader.read_exact(&mut vec![0; length]).unwrap();
        let head =
            format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n", reply.len());
        stream.write_all((head + &reply).as_bytes()).unwrap();
    });
    let brief = d.join("brief.txt");
    std::fs::write(&brief, "A ball on a pedestal.").unwrap();
    let takes = d.join("takes");
    let out = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args([Path::new("agent"), &brief, Path::new("--out"), &takes, Path::new("--turns"), Path::new("1")])
        .args([Path::new("--assets"), &d.join("reg")])
        .env("ANTHROPIC_BASE_URL", &url)
        .env("ANTHROPIC_API_KEY", "test")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    server.join().unwrap();
    let metrics: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((&metrics["turns"], &metrics["tokens"], &metrics["best"]["errors"]), (&1.into(), &55.into(), &0.into()));
    let take = takes.join("1");
    assert_eq!(std::fs::read_to_string(take.join("program.py")).unwrap(), program);
    for file in ["scene.json", "diagnostics.json", "camera.png", "top.png"] {
        assert!(take.join(file).exists(), "{file}");
    }
}
