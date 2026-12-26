//! The `aes` binary end to end, on a scene of primitives so no registry asset is needed.

use serde_json::{Value, json};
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

/// The `aes` command with `args`, its registry inside `at`.
fn command(at: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_aes"));
    c.args(args).arg("--assets").arg(at.join("reg"));
    c
}

fn json_lines(stdout: &[u8]) -> Vec<Value> {
    let text = String::from_utf8_lossy(stdout);
    text.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}"))).collect()
}

#[test]
fn a_render_split_by_frames_equals_the_whole_and_reports_itself_as_json_lines() {
    let d = dir("split");
    let ir = ir(&d, (64, 36));
    let render = |out: &str, more: &[&str]| {
        let out = d.join(out);
        let args = [&["render", ir.to_str().unwrap(), "--spp", "2", "--json", "--out", out.to_str().unwrap()], more];
        let ran = command(&d, &args.concat()).output().unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
        json_lines(&ran.stdout)
    };
    let said = render("whole", &[]);
    let frames: Vec<&Value> = said.iter().filter(|e| e["event"] == "frame").collect();
    assert_eq!(frames.iter().map(|e| e["frame"].as_u64().unwrap()).collect::<Vec<_>>(), [0, 1, 2]);
    assert!(frames.iter().all(|e| e["total"] == 3 && e["ms"].as_f64().unwrap() > 0.0), "{said:?}");
    assert_eq!(said.last().unwrap()["event"], "done");
    render("parts", &["--frames", "0..1"]);
    render("parts", &["--frames", "1..3"]);
    render("one.png", &["--frame", "1"]);
    let file = |at: &str| std::fs::read(d.join(at)).unwrap();
    for f in ["f_00000.png", "f_00001.png", "f_00002.png"] {
        assert!(file(&format!("whole/{f}")) == file(&format!("parts/{f}")), "{f}");
    }
    assert!(file("one.png") == file("whole/f_00001.png"));
    assert!(file("whole/f_00000.png") != file("whole/f_00002.png"), "the ball rises");
}

#[test]
fn a_killed_render_leaves_no_video_under_its_name() {
    let d = dir("killed");
    let mut scene: Value = serde_json::from_slice(&std::fs::read(ir(&d, (320, 180))).unwrap()).unwrap();
    scene["output"]["duration"] = json!(60.0);
    let long = d.join("long.json");
    std::fs::write(&long, scene.to_string()).unwrap();
    let out = d.join("shot.mp4");
    let args = ["render", long.to_str().unwrap(), "--spp", "1", "--json", "--out", out.to_str().unwrap()];
    let mut child = command(&d, &args).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
    assert!(lines.any(|l| l.unwrap().contains("\"frame\"")));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!out.exists());
}

#[test]
fn inspect_boxes_a_node_where_the_render_has_it() {
    let d = dir("inspect");
    let mut scene: Value = serde_json::from_slice(&std::fs::read(ir(&d, (320, 180))).unwrap()).unwrap();
    scene["camera"]["projection"] = json!({"kind": "orthographic", "height": 0.6});
    let ortho = d.join("ortho.json");
    std::fs::write(&ortho, scene.to_string()).unwrap();
    let (ir, png) = (ortho.to_str().unwrap(), d.join("still.png"));
    let ran = command(&d, &["inspect", ir, "--time", "0"]).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    let seen: Value = serde_json::from_slice(&ran.stdout).unwrap();
    assert_eq!((&seen["frames"], &seen["clips"]["up"]), (&json!(3), &json!([0.0, 0.1])));
    let args = ["render", ir, "--time", "0", "--spp", "16", "--out", png.to_str().unwrap()];
    assert!(command(&d, &args).output().unwrap().status.success());

    let mut reader =
        png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap())).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    let hit = |i: &usize| pixels[4 * i + 3] > 0;
    let (xs, ys): (Vec<f64>, Vec<f64>) =
        (0..320 * 180).filter(hit).map(|i| ((i % 320) as f64, (i / 320) as f64)).unzip();
    let least = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let most = |v: &[f64]| v.iter().copied().fold(0.0, f64::max) + 1.0;
    let drawn = [least(&xs), least(&ys), most(&xs), most(&ys)];
    let nodes = &seen["at"][0]["nodes"];
    let side = |node: &str, k: usize| nodes[node]["bbox"][k].as_f64().unwrap();
    for (k, drawn) in drawn.into_iter().enumerate() {
        let pick = if k < 2 { f64::min } else { f64::max };
        let told = pick(side("ped", k), side("ball", k));
        assert!((told - drawn).abs() <= 1.0, "side {k}: {told} told, {drawn} drawn; {nodes}");
    }
}

#[test]
fn check_fails_on_an_error_and_names_it() {
    let d = dir("check");
    let good = ir(&d, (320, 180));
    let mut scene: Value = serde_json::from_slice(&std::fs::read(&good).unwrap()).unwrap();
    let check = |ir: &Path| {
        let ran = command(&d, &["check", ir.to_str().unwrap()]).output().unwrap();
        let found: Vec<Value> = serde_json::from_slice(&ran.stdout).unwrap();
        (
            ran.status.code(),
            found.iter().filter(|f| f["severity"] == "error").map(|f| f["code"].clone()).collect::<Vec<_>>(),
        )
    };
    assert_eq!(check(&good), (Some(0), vec![]));
    // Without its support the ball hangs in the air.
    scene["nodes"][1]["placement"] = json!({"kind": "at", "position": [0.0, 1.0, 0.0], "rotation": [0.0, 0.0, 0.0]});
    let bad = d.join("bad.json");
    std::fs::write(&bad, scene.to_string()).unwrap();
    let (code, errors) = check(&bad);
    assert!(code == Some(1) && errors.contains(&json!("PHY002")), "{code:?} {errors:?}");
}

#[test]
fn an_asset_is_listed_once_its_file_decodes() {
    let d = dir("asset");
    let broken = d.join("broken.glb");
    std::fs::write(&broken, "junk").unwrap();
    let ingest = |file: &Path| {
        let args = ["asset", "ingest", "quads", file.to_str().unwrap(), "--license", "owned"];
        command(&d, &args).output().unwrap().status.code()
    };
    assert_eq!(ingest(&broken), Some(2));
    assert_eq!(ingest(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/meshes/quads.glb"))), Some(0));
    let listed: Value = serde_json::from_slice(&command(&d, &["asset", "list"]).output().unwrap().stdout).unwrap();
    assert_eq!((&listed["quads"]["kind"], &listed["quads"]["license"]["kind"]), (&json!("mesh"), &json!("owned")));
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
    for file in ["scene.json", "diagnostics.json", "photo.png", "camera.png", "top.png"] {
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
    assert!(stderr.starts_with("anthropic: ") && stderr.contains("no credential"), "{out:?}");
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
        .args([Path::new("--blender"), Path::new(&blender), Path::new("--samples"), Path::new("4")])
        .args([Path::new("--renders"), &d.join("renders")])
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
    for condition in ["dsl", "bpy"] {
        assert!(d.join("renders").join(condition).join("move_box/Camera.png").exists(), "{rows:#?}");
    }
}

#[test]
fn the_scene_in_the_cli_guide_is_valid() {
    let guide = include_str!("../../../docs/cli.md");
    let scene = guide.split("```json\n").nth(1).unwrap().split("```").next().unwrap();
    let ir = dir("guide").join("element.json");
    std::fs::write(&ir, scene).unwrap();
    aes(&["validate".as_ref(), &ir]);
}

#[test]
fn a_render_no_one_can_use_fails_with_a_reason() {
    let d = dir("useless");
    let ir = ir(&d, (64, 36));
    let video = d.join("a.mp4");
    let render = |spp: &str| {
        let args = ["render", ir.to_str().unwrap(), "--json", "--spp", spp, "--out", video.to_str().unwrap()];
        let pipe = std::process::Stdio::piped;
        command(&d, &args).stdout(pipe()).stderr(pipe()).spawn().unwrap()
    };
    assert_eq!(render("0").wait().unwrap().code(), Some(2));
    let mut unheard = render("1");
    drop(unheard.stdout.take());
    let out = unheard.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!video.exists());
}

/// Runs `aes` on a scene in `fixtures/comp`.
fn on_comp(command: &str, scene: &str, more: &[&str]) -> std::process::Output {
    let comp = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/comp");
    Command::new(env!("CARGO_BIN_EXE_aes"))
        .arg(command)
        .arg(comp.join(scene).join("scene.json"))
        .args(more)
        .output()
        .unwrap()
}

#[test]
fn a_keepframe_scene_is_drawn_from_its_own_folder_and_fonts() {
    let d = dir("comp");
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/comp/fonts");
    let render = |scene: &str, out: &str, more: &[&str]| {
        let out = d.join(out);
        let ran = on_comp("render", scene, &[&["--json", "--out", out.to_str().unwrap()], more].concat());
        assert!(
            ran.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&ran.stderr)
        );
        json_lines(&ran.stdout)
    };
    let said = render("video", "frames", &["--frames", "4..7"]);
    let frames: Vec<&Value> = said.iter().filter(|e| e["event"] == "frame").map(|e| &e["frame"]).collect();
    assert_eq!((frames, &said.last().unwrap()["event"]), (vec![&json!(4), &json!(5), &json!(6)], &json!("done")));
    render("video", "one.png", &["--frame", "5"]);
    let file = |at: &str| std::fs::read(d.join(at)).unwrap();
    assert!(file("one.png") == file("frames/f_00005.png") && file("one.png") != file("frames/f_00004.png"));
    // The end is one frame past the last, where nothing shows any more.
    render("video", "last.png", &["--frame", "29"]);
    render("video", "end.png", &["--time", "1"]);
    assert!(file("end.png") == file("last.png"));
    // The labels name no font, so they get a stand-in, and the render says so.
    let said = render("ui", "ui.mp4", &["--fonts", fonts.to_str().unwrap()]);
    assert_eq!((&said[0]["event"], &said[0]["diagnostics"][0]["code"]), (&json!("diagnostics"), &json!("COMP004")));
    assert!(file("ui.mp4").len() > 1000);
    let ran = on_comp("render", "ui", &["--out", d.join("none.mp4").to_str().unwrap()]);
    assert_eq!(ran.status.code(), Some(1), "no folder has any font");
    assert!(String::from_utf8_lossy(&ran.stdout).contains("COMP003") && !d.join("none.mp4").exists());
}

#[test]
fn inspect_boxes_the_elements_of_a_keepframe_scene_as_chromium_does() {
    let ran = on_comp("inspect", "sprites", &["--frame", "0"]);
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    let seen: Value = serde_json::from_slice(&ran.stdout).unwrap();
    let theirs = include_str!("../../../fixtures/comp/sprites/chromium/boxes.json");
    let theirs: Value = serde_json::from_str(theirs).unwrap();
    let elements = seen["at"][0]["elements"].as_object().unwrap();
    let mut compared = 0;
    for (id, e) in elements.iter().filter(|(_, e)| !e["bbox"].is_null()) {
        for k in 0..4 {
            let [a, b] = [&e["bbox"][k], &theirs["0"][id][k]].map(|v| v.as_f64().unwrap());
            assert!((a - b).abs() < 0.1, "{id}: {} for {}", e["bbox"], theirs["0"][id]);
        }
        compared += 1;
    }
    assert!(compared > 3, "{elements:?}");
    let at = |more: &[&str]| -> Value { serde_json::from_slice(&on_comp("inspect", "sprites", more).stdout).unwrap() };
    assert_eq!(at(&["--time", "1"])["at"], at(&["--frame", "29"])["at"]);
}

#[test]
fn a_keepframe_scene_that_would_be_drawn_wrong_is_not_drawn() {
    let d = dir("comp-wrong");
    let out = d.join("a.png");
    let to = ["--frame", "0", "--out", out.to_str().unwrap()];
    let told = |ran: std::process::Output| {
        let said = String::from_utf8_lossy(&[ran.stdout, ran.stderr].concat()).into_owned();
        (ran.status.code(), said)
    };
    let (code, said) = told(on_comp("render", "sprites", &[&to[..], &["--size", "64x36"]].concat()));
    assert!(code == Some(2) && said.contains("own size"), "{said}");
    let ran =
        command(&d, &[&["render", ir(&d, (64, 36)).to_str().unwrap(), "--fonts", "x"], &to[..]].concat()).output();
    let (code, said) = told(ran.unwrap());
    assert!(code == Some(2) && said.contains("--fonts"), "{said}");
    // Its pictures stay behind.
    let scene = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/comp/sprites/scene.json");
    std::fs::copy(scene, d.join("alone.json")).unwrap();
    let ran = Command::new(env!("CARGO_BIN_EXE_aes")).arg("render").arg(d.join("alone.json")).args(to).output();
    let (code, said) = told(ran.unwrap());
    assert!(code == Some(1) && said.contains("COMP002"), "{said}");
    assert!(!out.exists());
}

#[test]
fn a_scene_two_inspect_reports_effective_text_size() {
    let d = dir("comp2-inspect");
    let scene = json!({
        "schema": "keepframe.scene/2", "id": "t", "size": [320, 180], "fps": 30, "frames": 10,
        "background": {"kind": "color", "value": "#000000"},
        "elements": [{
            "id": "title", "kind": "text", "visible": [0, 9],
            "canonical": {"width": 200, "height": 40, "anchor": [0.0, 0.0], "text": "Hello",
                "color": "#ffffff", "font": {"family_guess": "Josefin Slab", "weight": 700, "size_px": 30.0}},
            "tracks": {
                "x": {"keys": [{"t": 0, "v": 10.0}]},
                "y": {"keys": [{"t": 0, "v": 10.0}]},
                "sx": {"keys": [{"t": 0, "v": 1.0}, {"t": 5, "v": 1.5}]},
                "sy": {"keys": [{"t": 0, "v": 1.0}, {"t": 5, "v": 0.8}]},
            },
            "z": {"keys": [{"t": 0, "v": 1}]},
        }],
    });
    let path = d.join("scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    let ran =
        Command::new(env!("CARGO_BIN_EXE_aes")).arg("inspect").arg(&path).args(["--frame", "5"]).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    let seen: Value = serde_json::from_slice(&ran.stdout).unwrap();
    let e = &seen["at"][0]["elements"]["title"];
    assert!((e["size_px"].as_f64().unwrap() - 45.0).abs() < 0.001, "30 * max(1.5, 0.8): {e}");
    assert!(e["bbox"].is_array(), "{e}");
    assert_eq!(e["opacity"], 1.0);
}

#[test]
fn a_scene_two_render_reports_motion_blur_and_its_overrides() {
    let d = dir("comp2-render");
    std::fs::create_dir_all(d.join("assets")).unwrap();
    let patch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/comp/sprites/assets/patch.png");
    std::fs::copy(patch, d.join("assets/patch.png")).unwrap();
    let scene = json!({
        "schema": "keepframe.scene/2", "id": "t", "size": [64, 36], "fps": 30, "frames": 30,
        "background": {"kind": "color", "value": "#000000"},
        "post": {
            "grain": {"amount": 0.1, "seed": 1234567, "variants": 6, "blend": "overlay"},
            "vignette": {"amount": 0.2},
        },
        "motion_blur": {"shutter": 0.5, "max_samples": 8, "start_threshold": 0.002, "split_threshold": 0.004},
        "elements": [{
            "id": "box", "kind": "sprite", "visible": [0, 29],
            "canonical": {"width": 6.0, "height": 10.0, "anchor": [0.0, 0.0], "texture": "assets/patch.png"},
            "tracks": {
                "x": {"keys": [{"t": 0, "v": -60.0}, {"t": 10, "v": 120.0}]},
                "y": {"keys": [{"t": 0, "v": 13.0}]},
            },
            "z": {"keys": [{"t": 0, "v": 1}]},
        }],
    });
    let path = d.join("scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    let run = |more: &[&str]| {
        let out = d.join("shot.png");
        let args =
            [&["render", path.to_str().unwrap(), "--json", "--frame", "5", "--out", out.to_str().unwrap()], more]
                .concat();
        let ran = Command::new(env!("CARGO_BIN_EXE_aes")).args(&args).output().unwrap();
        assert!(
            ran.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&ran.stderr)
        );
        json_lines(&ran.stdout)
    };
    let said = run(&["--shutter", "0.5", "--samples", "8"]);
    let frame = said.iter().find(|e| e["event"] == "frame").unwrap();
    let (samples, blurred) = (frame["samples"].as_u64().unwrap(), &frame["blurred"]);
    assert!((3..=8).contains(&samples) && *blurred == json!(true), "{frame}");
    let done = said.last().unwrap();
    assert_eq!(
        (done["event"].as_str(), done["frames"].as_u64(), done["samples"].as_u64(), done["blurred"].as_u64()),
        (Some("done"), Some(1), Some(samples), Some(1)),
        "{done}"
    );
    let said = run(&["--samples", "1"]);
    let frame = said.iter().find(|e| e["event"] == "frame").unwrap();
    assert_eq!((frame["samples"].as_u64(), &frame["blurred"]), (Some(1), &json!(false)), "{frame}");
    let done = said.last().unwrap();
    assert_eq!(
        (done["frames"].as_u64(), done["samples"].as_u64(), done["blurred"].as_u64()),
        (Some(1), Some(1), Some(0)),
        "{done}"
    );
    let bad = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args(["render", path.to_str().unwrap(), "--shutter", "nan", "--out", d.join("bad.png").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2), "an invalid shutter is a usage error");
    let too_many = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args(["render", path.to_str().unwrap(), "--samples", "257", "--out", d.join("many.png").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(too_many.status.code(), Some(2), "over 256 samples is a usage error");
    let ir_scene = ir(&d, (64, 36));
    let out = d.join("ir.png");
    let ran = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args(["render", ir_scene.to_str().unwrap(), "--spp", "1", "--shutter", "0.5", "--out", out.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(2), "{}", String::from_utf8_lossy(&ran.stderr));
    assert!(String::from_utf8_lossy(&ran.stderr).contains("--shutter"));
}

#[test]
fn a_comp_v3_program_compiles_validates_and_renders_video_with_audio() {
    let d = dir("comp3-e2e");
    let wav = d.join("tone.wav");
    let synth = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=0.4"])
        .arg(&wav)
        .output()
        .unwrap();
    assert!(synth.status.success(), "{}", String::from_utf8_lossy(&synth.stderr));

    // Sibling helper module imported by main.py.
    std::fs::write(
        d.join("theme.py"),
        r##"
import aesthetic as ae
import aesthetic.comp as c

def card(cid: str, x: float, y: float, color: str):
    return ae.layer.shape(
        cid,
        90.0,
        56.0,
        fill=color,
        corner_radius=12.0,
        visible=(0, 11),
        tracks=c.tracks(x=c.track([(0, x)]), y=c.track([(0, y)])),
        z=c.track([(0, 1)]),
    )
"##,
    )
    .unwrap();

    let main_py = d.join("main.py");
    std::fs::write(
        &main_py,
        r##"
import aesthetic as ae
import aesthetic.comp as c
import theme

shot1 = ae.shot(
    "intro",
    6,
    background=c.bg_color("#101422"),
    camera=c.camera(zoom=c.track([(0, 1.0), (5, 1.08)])),
    elements=[
        ae.layer.viewport(
            "viewport",
            120.0,
            72.0,
            corner_radius=14.0,
            visible=(0, 5),
            tracks=c.tracks(x=c.track([(0, 80.0)]), y=c.track([(0, 45.0)])),
            z=c.track([(0, 1)]),
            children=[theme.card("c1", 60.0, 36.0, "#ff5566")],
        ),
    ],
)

shot2 = ae.shot(
    "outro",
    6,
    background=c.bg_color("#1a1026"),
    transition_in=ae.transition("crossfade", duration=2),
    elements=[
        theme.card("c2", 80.0, 45.0, "#44ccff"),
    ],
)

scene = ae.comp(
    "e2e_demo",
    size=(160, 90),
    fps=30,
    shots=[shot1, shot2],
    audio=[ae.audio.track("bgm", "tone.wav", start=0.0, volume=0.7, fade_in=0.05, fade_out=0.05)],
)
"##,
    )
    .unwrap();

    // 1. Compile multi-file .py -> scene.json
    let compiled = Command::new(env!("CARGO_BIN_EXE_aes")).arg("compile").arg(&main_py).output().unwrap();
    assert!(compiled.status.success(), "{}", String::from_utf8_lossy(&compiled.stderr));
    let scene_json = d.join("scene.json");
    std::fs::write(&scene_json, &compiled.stdout).unwrap();
    let parsed: Value = serde_json::from_slice(&compiled.stdout).unwrap();
    assert_eq!(parsed["schema"], "keepframe.scene/3");
    assert_eq!(parsed["frames"], 10); // 6 + 6 - 2 overlap

    // 2. Validate scene.json
    let validated = Command::new(env!("CARGO_BIN_EXE_aes")).arg("validate").arg(&scene_json).output().unwrap();
    assert!(validated.status.success(), "{}", String::from_utf8_lossy(&validated.stderr));

    // 3. Render scene.json -> out.mp4 with muxed AAC audio
    let mp4 = d.join("out.mp4");
    let rendered = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args(["render", scene_json.to_str().unwrap(), "--out", mp4.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(rendered.status.success(), "{}", String::from_utf8_lossy(&rendered.stderr));

    let vprobe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames,width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(&mp4)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&vprobe.stdout).trim(), "160,90,10");

    let aprobe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
        .arg(&mp4)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&aprobe.stdout).trim(), "aac");

    // 4. Direct render from .py -> single frame PNG
    let png_path = d.join("frame5.png");
    let direct = Command::new(env!("CARGO_BIN_EXE_aes"))
        .args(["render", main_py.to_str().unwrap(), "--frame", "5", "--out", png_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(direct.status.success(), "{}", String::from_utf8_lossy(&direct.stderr));
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png_path).unwrap())).read_info().unwrap();
    assert_eq!((dec.info().width, dec.info().height), (160, 90));
}
