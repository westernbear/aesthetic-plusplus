//! The directing loop end to end on the DSL, with scripted replies standing in for the LLMs.

use aes_assets::Registry;
use aes_render::Gpu;
use aesthetic_plusplus_agent::{
    Brief, Budget, CANDIDATES, DslEngine, Engine, LlmClient, Message, Part, Reply, Role, SceneBackend, direct,
    distance, metrics,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::OnceLock;

/// Replies in order, each 100 tokens in and 10 out; records what it was sent.
struct Scripted {
    replies: RefCell<VecDeque<String>>,
    sent: RefCell<Vec<(String, Vec<Message>)>>,
}

impl Scripted {
    fn new(replies: &[&str]) -> Self {
        Scripted { replies: RefCell::new(replies.iter().map(|r| r.to_string()).collect()), sent: RefCell::default() }
    }
}

impl LlmClient for Scripted {
    fn send(&self, system: &str, messages: &[Message]) -> Result<Reply, String> {
        self.sent.borrow_mut().push((system.into(), messages.to_vec()));
        let text = self.replies.borrow_mut().pop_front().ok_or("out of replies")?;
        Ok(Reply { text, input_tokens: 100, output_tokens: 10 })
    }
}

fn program(size: &str, azimuth: u32) -> String {
    format!(
        r##"import aesthetic as ae
from aesthetic.units import cm, deg

stage = ae.geo.stage("stage")
box = ae.place_on(ae.geo.round_box("box", size={size}, fillet=cm(1)), stage)
orb = ae.place_on(ae.geo.sphere("orb", radius=cm(3)), stage)

scene = ae.scene(
    "main",
    nodes=[stage, box, orb],
    camera=ae.cam.shot("cam", target=box, azimuth=deg({azimuth})),
    constraints=[
        ae.frame(box, slot="center", depth="mid", size=0.5),
        ae.frame(orb, slot="bottom_left", depth="fore"),
        ae.separate(box, orb),
    ],
    look=ae.presets.hero().replace(environment=ae.light.flat("#808080")),
)
"##
    )
}

const GOOD: &str = "(cm(8), cm(8), cm(8))";

fn gpu() -> &'static Gpu {
    static GPU: OnceLock<Gpu> = OnceLock::new();
    GPU.get_or_init(|| Gpu::new().unwrap())
}

fn engine() -> Engine {
    let root = std::env::temp_dir().join(format!("aes-agent-direct-{}", std::process::id()));
    Engine { gpu: gpu().clone(), assets: Registry::open(&root).unwrap() }
}

fn brief() -> Brief {
    Brief {
        text: "A rounded box spins on a stage beside 3D text.".into(),
        reference: None,
        predicates: vec![],
        start: None,
    }
}

fn pngs(m: &Message) -> usize {
    m.parts.iter().filter(|p| matches!(p, Part::Png(_))).count()
}

#[test]
fn programs_are_repaired_by_edits_and_the_judge_orders_the_takes() {
    let broken = program("(8, 8, 8)", 10);
    let fix = format!("<<<<<<< SEARCH\nsize=(8, 8, 8)\n=======\nsize={GOOD}\n>>>>>>> REPLACE");
    let takes: Vec<String> = [0, 25, 40].iter().map(|az| program(GOOD, *az)).collect();
    let writer = Scripted::new(&[
        &format!("```python\n{broken}```"),
        &fix,
        &format!("Here:\n```python\n{}```", takes[0]),
        &takes[1],
        &format!("```\n{}```", takes[2]),
    ]);
    let judge = Scripted::new(&["Take 3 is best, then 1."]);
    let mut engine = engine();
    let mut budget = Budget { turns: 8, tokens: 1_000_000 };
    let ranked = direct(&writer, &judge, &mut DslEngine, &mut engine, &brief(), &mut budget);

    assert_eq!(ranked.len(), CANDIDATES);
    let errors: Vec<_> = ranked.iter().flat_map(|t| &t.attempt.diagnostics).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    assert_eq!(ranked[0].program, takes[1], "the judge's take 3 comes first");
    assert_eq!(ranked[1].program, program(GOOD, 10), "take 1, repaired by its edit");
    assert_eq!((ranked[1].turns, ranked[1].tokens), (2, 220));
    assert_eq!(ranked[2].program, takes[0]);
    assert!(ranked.iter().all(|t| t.attempt.views.len() == 4 && t.attempt.scene.is_some()));
    assert_eq!(budget, Budget { turns: 3, tokens: 1_000_000 - 5 * 110 });
    let m = metrics(&ranked);
    assert_eq!((m.clean_takes, m.turns, m.tokens), (4, 5, 550));

    let sent = writer.sent.borrow();
    let (system, repair) = &sent[1];
    assert!(system.contains("ae.place_on[") && system.contains("ae.geo.round_box("), "{system}");
    assert_eq!(repair.iter().map(|m| m.role).collect::<Vec<_>>(), [Role::User, Role::Assistant, Role::User]);
    let Part::Text(findings) = &repair[2].parts[0] else { panic!("findings come first") };
    assert!(findings.contains("DSL001"), "{findings}");
    assert_eq!(pngs(&repair[2]), 0, "a program that does not compile has no views");
    assert_eq!(sent[2].1.len(), 1, "the next program starts a fresh conversation");
    let judged = &judge.sent.borrow()[0].1;
    assert_eq!(pngs(&judged[0]), 4, "the judge sees each take's camera view");
}

#[test]
fn every_program_edits_the_start_program_and_the_take_is_measured_against_a_goal() {
    let start = program(GOOD, 10);
    let turn = "<<<<<<< SEARCH\ndeg(10)\n=======\ndeg(40)\n>>>>>>> REPLACE";
    let writer = Scripted::new(&[turn; CANDIDATES]);
    let mut engine = engine();
    let brief = Brief { start: Some(start.clone()), ..brief() };
    let mut budget = Budget { turns: 8, tokens: u64::MAX };
    let ranked = direct(&writer, &Scripted::new(&[]), &mut DslEngine, &mut engine, &brief, &mut budget);

    assert_eq!(ranked.len(), CANDIDATES);
    assert!(ranked.iter().all(|t| t.program == program(GOOD, 40)));
    let opening = &writer.sent.borrow()[0].1[0];
    let Part::Text(shown) = &opening.parts[1] else { panic!("the start program follows the brief") };
    assert!(shown.contains(&start), "{shown}");
    assert_eq!(pngs(opening), 4, "with its run's views");

    // A goal that differs from the take in one light: 1 stop brighter, 0.1 rad higher.
    let take = aes_dsl::compile(&ranked[0].program).unwrap();
    let mut goal = take.clone();
    goal.look.lights[0].exposure += 1.0;
    goal.look.lights[0].elevation.0 += 0.1;
    let resolve = |scene: &aes_ir::Scene| aes_scene::resolve(scene, &engine.assets, &mut vec![]).unwrap();
    let d = distance(&resolve(&take), &resolve(&goal));
    let n = take.look.lights.len() as f64;
    assert_eq!((d.nodes, d.camera, d.view), (Some(0.0), 0.0, 0.0));
    assert!((d.exposure.unwrap() - 1.0 / n).abs() < 1e-12 && (d.direction.unwrap() - 0.1 / n).abs() < 1e-12, "{d:?}");

    // An empty group holds nothing to measure, wherever it is; where the camera looks is the view.
    let with_aim = |x: f64| {
        let mut scene = take.clone();
        let mut aim = scene.nodes[0].clone();
        (aim.id, aim.kind) = (aes_ir::NodeId("aim".into()), aes_ir::NodeKind::Group { children: vec![] });
        (aim.material, aim.bevel, aim.voids) = (None, None, vec![]);
        let position = [aes_ir::Length(x), aes_ir::Length(0.0), aes_ir::Length(0.0)];
        aim.placement = Some(aes_ir::Placement::At { position, rotation: [aes_ir::Angle(0.0); 3] });
        scene.nodes.push(aim);
        resolve(&scene)
    };
    let (near, mut far) = (with_aim(0.0), with_aim(1.0));
    assert_eq!(distance(&near, &far).nodes, Some(0.0));
    far.rest_camera.target[0] += 1.0;
    assert!(distance(&near, &far).view > 0.01);
}

#[test]
fn a_program_that_stays_broken_is_written_again_and_its_best_attempt_kept() {
    let broken = program("(8, 8, 8)", 30);
    let edit = |from: u32, to: u32| format!("<<<<<<< SEARCH\ndeg({from})\n=======\ndeg({to})\n>>>>>>> REPLACE");
    let writer = Scripted::new(&[
        &broken,
        "<<<<<<< SEARCH\nnot in the program\n=======\nx\n>>>>>>> REPLACE",
        &edit(30, 31),
        &edit(31, 32),
        &program(GOOD, 40),
    ]);
    let mut engine = engine();
    // One program's share: the whole budget over CANDIDATES.
    let mut budget = Budget { turns: 5 * CANDIDATES as u32, tokens: u64::MAX };
    let ranked = direct(&writer, &Scripted::new(&[]), &mut DslEngine, &mut engine, &brief(), &mut budget);

    let sent = writer.sent.borrow();
    let Part::Text(missed) = &sent[2].1[4].parts[0] else { panic!() };
    assert!(missed.contains("EDT003"), "{missed}");
    assert_eq!(sent[4].1.len(), 1, "after REPAIRS repairs the program is written from scratch");
    assert_eq!(ranked[0].program, program(GOOD, 40));
    assert_eq!(ranked[0].turns, 5);
}

#[test]
fn the_language_shows_what_every_scene_needs_and_what_the_brief_names() {
    let language = DslEngine.language(&brief());
    let shown: Vec<&str> = language.split("\n\n").filter(|s| s.starts_with("ae.")).collect();
    assert!(shown.len() <= 40, "{} symbols", shown.len());
    for call in [
        "ae.scene(",
        "ae.cam.shot(",
        "ae.presets.hero(",
        "ae.place_on[",
        "ae.frame(",
        "ae.units.cm(",
        "ae.motion.spin(",
    ] {
        assert!(shown.iter().any(|s| s.starts_with(call)), "{call} missing from\n{language}");
    }
    let text3d = shown.iter().find(|s| s.starts_with("ae.geo.text3d(")).expect("the brief names 3D text");
    assert!(text3d.contains("= \"Pretendard\""), "defaults read as values: {text3d}");
}
