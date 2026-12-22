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
    let mut flat = scene;
    flat.camera.projection = aes_ir::Projection::Orthographic { height: aes_ir::Length(0.5) };
    std::fs::write(&path, aes_ir::canonical_json(&flat)).unwrap();
    aes(&[Path::new("export"), &path, Path::new("--out"), &glb, Path::new("--assets"), &d.join("reg")]);
    let bytes = std::fs::read(&glb).unwrap();
    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    let camera = &json["cameras"][0];
    assert_eq!(camera["type"], "orthographic");
    assert_eq!(camera["orthographic"]["ymag"], 0.25);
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

/// A Messages API that answers each message request, one per connection, with the next text in
/// `texts`, 50 tokens in and 5 out, and the credential check with an empty model list.
fn messages_api(texts: Vec<String>) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut texts = texts.into_iter().peekable();
        while texts.peek().is_some() {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                head += &line;
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let reply = if head.starts_with("GET /v1/models") {
                serde_json::json!({"data": [], "has_more": false, "first_id": null, "last_id": null})
            } else {
                serde_json::json!({
                    "id": "msg_1",
                    "model": "claude-opus-5-5",
                    "content": [{"type": "text", "text": texts.next().unwrap()}],
                    "stop_reason": "end_turn",
                    "usage": {"input_tokens": 50, "output_tokens": 5},
                })
            }
            .to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
                reply.len()
            );
            stream.write_all((head + &reply).as_bytes()).unwrap();
        }
    });
    (url, server)
}

#[test]
fn agent_directs_a_brief_through_the_messages_api_and_writes_each_take() {
    let d = dir("agent");
    let program = "import aesthetic as ae\nfrom aesthetic.units import cm\n\n\
        ped = ae.geo.round_box(\"ped\", (cm(40), cm(10), cm(40)))\n\
        ball = ae.place_on(ae.geo.sphere(\"ball\", cm(6)), ped)\n\
        scene = ae.scene(\"main\", nodes=[ped, ball], camera=ae.cam.shot(\"cam\", target=ball), \
        look=ae.presets.clean().replace(environment=ae.light.flat(\"#606060\")))\n";
    // One Messages API call: the one turn the budget allows, and one take, so no judge.
    let (url, server) = messages_api(vec![format!("```python\n{program}```")]);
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

#[test]
fn the_brief_suite_reads_as_tasks() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/briefs.json");
    let out = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args([Path::new("eval"), &briefs])
        // No credential variable and no home to find an `ant auth login` profile in.
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .output()
        .unwrap();
    // The file is read before credentials are looked for.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("Claude API: ") && stderr.contains("no credential"), "{out:?}");
    let tasks: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(&briefs).unwrap()).unwrap();
    assert_eq!(tasks.len(), 30);
}

/// Needs Blender: `AES_BLENDER`, else `blender` on PATH.
#[cfg(feature = "blender")]
#[test]
fn eval_runs_a_task_from_its_start_under_both_conditions_and_measures_them_against_its_goal() {
    let d = dir("eval");
    let shot = |x: f64| {
        format!(
            "import bpy, math\n\
             bpy.ops.mesh.primitive_plane_add(size=4)\n\
             bpy.context.object.name = \"Floor\"\n\
             bpy.ops.mesh.primitive_cube_add(size=0.5, location=({x}, 0, 0.25))\n\
             bpy.context.object.name = \"Box\"\n\
             bpy.ops.object.camera_add(location=(0, -4, 1.5), rotation=(math.radians(75), 0, 0))\n\
             bpy.context.scene.camera = bpy.context.object\n"
        )
    };
    std::fs::write(d.join("start.py"), shot(0.0)).unwrap();
    std::fs::write(d.join("goal.py"), shot(1.0)).unwrap();
    let tasks = d.join("tasks.json");
    let task = serde_json::json!([{"id": "move_box", "text": "Move the box 1 m right.", "start": "start.py", "goal": "goal.py"}]);
    std::fs::write(&tasks, task.to_string()).unwrap();
    // One turn per condition: the DSL program is left as its start, the bpy program moves the box.
    let edit = |from: &str, to: &str| format!("<<<<<<< SEARCH\n{from}\n=======\n{to}\n>>>>>>> REPLACE");
    let (url, server) = messages_api(vec![
        edit("scene = Scene(", "scene = Scene("),
        edit("location=(0, 0, 0.25)", "location=(1, 0, 0.25)"),
    ]);
    let blender = std::env::var_os("AES_BLENDER").unwrap_or("blender".into());
    let out = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args([Path::new("eval"), &tasks, Path::new("--turns"), Path::new("1"), Path::new("--assets"), &d.join("reg")])
        .args([Path::new("--blender"), Path::new(&blender)])
        .env("ANTHROPIC_BASE_URL", &url)
        .env("ANTHROPIC_API_KEY", "test")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    server.join().unwrap();
    let rows: Vec<serde_json::Value> =
        String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let conditions: Vec<_> = rows.iter().map(|r| (r["task"].as_str(), r["condition"].as_str())).collect();
    assert_eq!(conditions, [(Some("move_box"), Some("dsl")), (Some("move_box"), Some("bpy"))], "{rows:#?}");
    for r in &rows {
        assert_eq!((&r["turns"], &r["tokens"]), (&1.into(), &55.into()), "{r:#}");
        assert!(r["best"].is_object(), "a take came back: {r:#}");
    }
    // Floor and box: the DSL take stays at the start, the box 1 m from its goal.
    let nodes = |r: &serde_json::Value| r["goal"]["nodes"].as_f64().unwrap();
    assert!((nodes(&rows[0]) - 0.5).abs() < 1e-6 && nodes(&rows[1]).abs() < 1e-6, "{rows:#?}");
}
