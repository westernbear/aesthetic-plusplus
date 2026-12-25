//! The way back into a real Blender: `AES_BLENDER`, else `blender` on PATH. `AES_KEEP` names a
//! folder that keeps the pictures.
#![cfg(feature = "blender")]

use aes_assets::Registry;
use aes_ir::Tonemap;
use aes_scene::{Resolved, resolve};
use aesthetic_plusplus_agent::{Blend, BlenderBpy, SceneBackend, Shot};
use std::path::PathBuf;

/// A room with one of everything the way back carries.
const ROOM: &str = r#"import bpy, math
scene = bpy.context.scene
scene.view_settings.view_transform = "AgX" if bpy.app.version >= (4, 0, 0) else "Filmic"
def worn(o, name, **sockets):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    bsdf = m.node_tree.nodes["Principled BSDF"]
    for key, value in sockets.items():
        bsdf.inputs[key.replace("_", " ")].default_value = value
    o.data.materials.append(m)
    return m, bsdf
def bsdf_of(o):
    return o.data.materials[0].node_tree.nodes["Principled BSDF"]
bpy.ops.mesh.primitive_plane_add(size=6)
floor = bpy.context.object
floor.name = "Floor"
worn(floor, "Ground", Base_Color=(0.6, 0.6, 0.6, 1), Roughness=0.7)
bpy.ops.mesh.primitive_cube_add(size=0.6, location=(-0.7, 0, 0.3), rotation=(0, 0, 0.4))
box = bpy.context.object
box.name = "Box"
m, bsdf = worn(box, "Veined", Roughness=0.4)
nodes, links = m.node_tree.nodes, m.node_tree.links
noise, ramp = nodes.new("ShaderNodeTexNoise"), nodes.new("ShaderNodeValToRGB")
noise.inputs["Scale"].default_value = 4
ramp.color_ramp.elements[0].color = (0.8, 0.1, 0.05, 1)
ramp.color_ramp.elements[1].color = (0.05, 0.1, 0.8, 1)
ramp.color_ramp.elements[0].position, ramp.color_ramp.elements[1].position = 0.4, 0.6
links.new(noise.outputs["Fac"], ramp.inputs["Fac"])
links.new(ramp.outputs["Color"], bsdf.inputs["Base Color"])
bpy.ops.mesh.primitive_uv_sphere_add(segments=48, ring_count=24, radius=0.35, location=(0.6, 0.1, 0.35))
ball = bpy.context.object
ball.name = "Ball"
bpy.ops.object.shade_smooth()
worn(ball, "Metal", Base_Color=(0.9, 0.7, 0.3, 1), Metallic=1.0, Roughness=0.3)
ball.shape_key_add(name="Basis")
tall = ball.shape_key_add(name="Tall")
for i, v in enumerate(ball.data.vertices):
    tall.data[i].co = (v.co.x * 0.7, v.co.y * 0.7, v.co.z * 1.8 + 0.28)
bpy.ops.object.light_add(type="AREA", location=(1.5, -1.5, 2.2), rotation=(math.radians(45), 0, math.radians(45)))
key = bpy.context.object
key.name, key.data.energy, key.data.size = "Key", 120, 0.8
bpy.ops.object.light_add(type="POINT", location=(-1.6, -1.2, 1.4))
fill = bpy.context.object
fill.name, fill.data.energy, fill.data.color, fill.data.shadow_soft_size = "Fill", 25, (0.6, 0.8, 1.0), 0.1
scene.world = bpy.data.worlds.new("World")
scene.world.use_nodes = True
scene.world.node_tree.nodes["Background"].inputs[0].default_value = (0.05, 0.05, 0.06, 1)
bpy.ops.object.camera_add(location=(0, -4, 1.6), rotation=(math.radians(74), 0, 0))
scene.camera = bpy.context.object
scene.camera.name = "Camera"
"#;

/// Changes to the room, in bpy.
const CHANGES: &[(&str, &str)] = &[
    ("nothing", ""),
    ("move", "box.location = (-0.3, -0.5, 0.5)\nbox.rotation_euler = (0.3, 0.2, 1.0)"),
    ("stretch", "box.scale = (1.0, 1.4, 0.6)"),
    ("gone", "bpy.data.objects.remove(box)"),
    (
        "new",
        "bpy.ops.mesh.primitive_cone_add(radius1=0.3, depth=0.8, location=(0, -0.8, 0.4))
worn(bpy.context.object, 'Red', Base_Color=(0.7, 0.05, 0.05, 1), Roughness=0.5)",
    ),
    ("remade", "mod = box.modifiers.new('Bevel', 'BEVEL')\nmod.width, mod.segments = 0.12, 6"),
    ("key", "ball.data.shape_keys.key_blocks['Tall'].value = 0.8"),
    (
        "area",
        "key.data.energy = 300\nkey.data.color = (1.0, 0.5, 0.3)\nkey.location = (0.5, -2.0, 2.5)
key.rotation_euler = (0.6, 0, 0.1)",
    ),
    (
        "point",
        "fill.location = (-0.4, -1.5, 0.6)\nfill.data.energy = 60\nfill.data.color = (0.2, 1.0, 0.3)",
    ),
    ("sun", "key.data.type = 'SUN'\nkey.data.energy = 3"),
    (
        "spot",
        "bpy.ops.object.light_add(type='SPOT', location=(0, -2, 2.5), rotation=(0.6, 0, 0))
bpy.context.object.data.energy = 200\nbpy.context.object.data.spot_size = 0.6",
    ),
    (
        "material",
        "b = ball.data.materials[0].node_tree.nodes['Principled BSDF'].inputs
b['Base Color'].default_value = (0.1, 0.5, 0.2, 1)\nb['Metallic'].default_value = 0.0\nb['Roughness'].default_value = 0.1",
    ),
    (
        "texture",
        "noise.inputs['Scale'].default_value = 9\nramp.color_ramp.elements[1].color = (0.9, 0.9, 0.1, 1)",
    ),
    (
        "map",
        "wide = floor.data.uv_layers.new(name='Wide')
for corner in wide.data:
    corner.uv = (corner.uv[0] * 3, corner.uv[1] * 3)
wide.active_render = True
t = floor.data.materials[0].node_tree
at, check = t.nodes.new('ShaderNodeTexCoord'), t.nodes.new('ShaderNodeTexChecker')
check.inputs['Scale'].default_value = 4
t.links.new(at.outputs['UV'], check.inputs['Vector'])
t.links.new(check.outputs['Color'], t.nodes['Principled BSDF'].inputs['Base Color'])",
    ),
    (
        "relief",
        "bump = nodes.new('ShaderNodeBump')
bump.inputs['Strength'].default_value, bump.inputs['Distance'].default_value = 0.6, 0.5
links.new(ramp.outputs['Color'], bump.inputs['Height'])
links.new(bump.outputs['Normal'], bsdf_of(box).inputs['Normal'])",
    ),
    (
        "camera",
        "scene.camera.location = (1.5, -3.2, 2.0)
scene.camera.rotation_euler = (math.radians(66), 0.1, math.radians(25))\nscene.camera.data.lens = 40",
    ),
    ("shift", "scene.camera.data.shift_x, scene.camera.data.shift_y = 0.12, -0.08"),
    (
        "world",
        "scene.world.node_tree.nodes['Background'].inputs[0].default_value = (0.3, 0.2, 0.1, 1)
scene.view_settings.exposure = 0.7",
    ),
    (
        "backdrop",
        "w = scene.world
w.node_tree.nodes['Background'].inputs[0].default_value = (0.2, 0.6, 0.9, 1)
w.cycles_visibility.diffuse = w.cycles_visibility.glossy = w.cycles_visibility.transmission = False",
    ),
    ("view", "scene.view_settings.view_transform = 'Standard'"),
];

/// Root mean square difference of two pictures' colors, in 0-1.
fn apart(a: &[u8], b: &[u8]) -> f64 {
    let [a, b] = [a, b].map(|png| aes_assets::decode(png).unwrap().into_rgb8());
    assert_eq!(a.dimensions(), b.dimensions());
    let sum: f64 = a.iter().zip(b.iter()).map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2)).sum();
    (sum / a.len() as f64).sqrt() / 255.0
}

fn keep(name: &str, png: &[u8]) {
    if let Some(dir) = std::env::var_os("AES_KEEP") {
        std::fs::write(PathBuf::from(dir).join(format!("{name}.png")), png).unwrap();
    }
}

fn blender() -> BlenderBpy {
    let path = std::env::var_os("AES_BLENDER").map_or_else(|| PathBuf::from("blender"), PathBuf::from);
    BlenderBpy::spawn(&path).expect("a Blender to run")
}

fn registry(name: &str) -> Registry {
    Registry::open(&std::env::temp_dir().join(format!("aes-blend-{name}-{}", std::process::id()))).unwrap()
}

fn photo(backend: &mut dyn SceneBackend, program: &str, scene: &Resolved, shot: &Shot) -> Vec<u8> {
    backend.photos(program, scene, None, shot).unwrap().unwrap().pop().unwrap().1
}

/// An edited scene is saved as a .blend file that looks as it did in the loop, where it was
/// changed and changed back before.
#[test]
fn an_edited_scene_is_saved_for_blender() {
    let (mut bpy, mut assets) = (blender(), registry("saved"));
    let shot = Shot { size: [256, 256], samples: 64, quick: true };
    let mut out = vec![];
    let (mut blend, begin) = Blend::open(&mut bpy, ROOM, &mut assets, &mut out).unwrap();
    let start = blend.scene(&begin, &mut assets, &mut out).unwrap_or_else(|| panic!("{out:#?}\n{begin}"));
    let edit = "import aesthetic as ae\nfrom aesthetic.units import cm\n\
        scene = ae.edit(\"start\", weigh=[ae.weigh(\"ball\", {\"Tall\": 0.8})], \
        wear=[ae.wear(\"ball\", ae.mat.plastic(\"#2040c0\"))], \
        poses=[ae.pose(\"box\", position=(cm(-30), cm(30), cm(50)))], \
        nodes=[ae.at(ae.geo.cone(\"hat\", cm(20), cm(40), material=ae.mat.rubber(\"#c02020\")), (cm(-60), cm(20), cm(60)))])\n";
    let scene = blend.scene(edit, &mut assets, &mut out).unwrap_or_else(|| panic!("{out:#?}"));
    let [start, scene] = [start, scene].map(|s| resolve(&s, &assets, &mut out).unwrap());
    let before = photo(&mut blend, "", &start, &shot);
    let want = photo(&mut blend, "", &scene, &shot);
    let file = std::env::temp_dir().join(format!("aes-saved-{}.blend", std::process::id()));
    blend.save(&scene, &file).unwrap();
    let opens = format!("import bpy\nbpy.ops.wm.open_mainfile(filepath={:?})\n", file.display().to_string());
    let got = photo(&mut bpy, &opens, &scene, &shot);
    keep("saved_want", &want);
    keep("saved_got", &got);
    let (off, by) = (apart(&got, &want), apart(&before, &want));
    assert!(off < 0.003 && by > 0.02, "{off:.4} off, for a change of {by:.4}");
    std::fs::remove_file(file).unwrap();
}

/// Each change made in bpy, brought into the IR and written back onto the scene as it was
/// before, gives the picture Blender takes of the changed scene, however often it is taken. The
/// scene comes through its emitted program, as the writer's do.
#[test]
fn a_change_in_the_ir_is_the_same_change_in_blender() {
    let (mut bpy, mut assets) = (blender(), registry("back"));
    let shot = Shot { size: [256, 256], samples: 64, quick: true };
    let mut wrong = vec![];
    for (name, change) in CHANGES {
        let program = format!("{ROOM}\n{change}\n");
        let mut out = vec![];
        let scene = bpy.scene(&program, &mut assets, &mut out).unwrap_or_else(|| panic!("{name}: {out:#?}"));
        let scene = aes_dsl::compile(&aes_dsl::emit::emit(&scene)).unwrap_or_else(|e| panic!("{name}: {e:#?}"));
        let goal = resolve(&scene, &assets, &mut out).unwrap_or_else(|| panic!("{name}: {out:#?}"));
        let want = photo(&mut bpy, &program, &goal, &shot);
        let before = photo(&mut bpy, ROOM, &goal, &shot);
        let (mut blend, _) = Blend::open(&mut bpy, ROOM, &mut assets, &mut out).unwrap();
        // The second picture: the first one's change has been taken back and made again.
        let [_, got] = [(); 2].map(|()| photo(&mut blend, "", &goal, &shot));
        let (off, by) = (apart(&got, &want), apart(&before, &want));
        eprintln!("{name}: {off:.4} off, for a change of {by:.4}");
        keep(&format!("{name}_want"), &want);
        keep(&format!("{name}_got"), &got);
        if off > 0.012 || by > 0.004 && off > by / 4.0 {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The path tracer's picture of an imported scene is Cycles' of the original.
#[test]
fn the_path_tracer_lights_a_scene_as_cycles_does() {
    let (mut bpy, mut assets) = (blender(), registry("lit"));
    let gpu = aes_render::Gpu::new().unwrap();
    let shot = Shot { size: [256, 256], samples: 256, quick: true };
    // Until Blender 4.0 the Principled BSDF's diffuse part dims toward grazing light, which the
    // IR's does not, so its pictures are a little darker.
    let old = bpy.scene(ROOM, &mut assets, &mut vec![]).unwrap().look.grade.tonemap == Tonemap::Filmic;
    let most = if old { 0.035 } else { 0.015 };
    let mut wrong = vec![];
    for (name, change) in CHANGES {
        let program = format!("{ROOM}\n{change}\nscene.render.resolution_x = scene.render.resolution_y = 256\n");
        let mut out = vec![];
        let scene = bpy.scene(&program, &mut assets, &mut out).unwrap_or_else(|| panic!("{name}: {out:#?}"));
        let resolved = resolve(&scene, &assets, &mut out).unwrap_or_else(|| panic!("{name}: {out:#?}"));
        let want = photo(&mut bpy, &program, &resolved, &shot);
        let tracer = aes_render::Tracer::new(&gpu, &resolved, &assets).unwrap();
        let traced = tracer.frame(0.0, 1024).unwrap();
        let got = aes_render::png(&aes_render::grade(&traced, &resolved.scene.look.grade, 0));
        let off = apart(&got, &want);
        eprintln!("{name}: {off:.4} off");
        keep(&format!("{name}_cycles"), &want);
        keep(&format!("{name}_aes"), &got);
        if off > most {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}
