"""Calls every builder once, so the golden for this file covers each of them.
`front_end.rs` checks that every public function of the prelude is called here."""

import aesthetic as ae
from aesthetic.units import cm, deg, m, mm, ms, rad, s

edits = ae.edit(
    "main", poses=[ae.pose("base", stretch=(1.0, 2.0, 1.0))], wear=[ae.wear("base", ae.mat.DEFAULT)],
    weigh=[ae.weigh("face", {"smile": 0.5})],
    nodes=[ae.place_on(ae.geo.sphere("pearl", cm(1)), ae.existing("base"))],
)
others = (ae.presets.look(weight=0.2), ae.presets.hero(), ae.presets.clean())
look = ae.presets.playful(take=2)
look = look.replace(
    lights=[
        *look.lights,
        ae.light.sun("sun", azimuth=deg(30), elevation=deg(50), kelvin=5200.0),
        ae.light.softbox("logo_light", azimuth=deg(-10), elevation=deg(5), target=ae.geo.sphere("a", cm(1)), color="#ff88cc"),
        ae.light.stand(ae.light.bulb("lamp", azimuth=deg(0), elevation=deg(90)), (m(0), m(2), m(0))),
        ae.light.spot("beam", azimuth=deg(40), elevation=deg(30), cone=deg(30), color="#88ccff"),
    ],
    environment=ae.light.flat("#202020", visible=True, backdrop="#304050"),
    grade=look.grade.replace(tonemap="filmic"),
)
lit = look.replace(environment=ae.light.hdri("studio_small_09", rotation=deg(90)))
grey = ae.mat.DEFAULT.replace(base_color=ae.color.linear("#808080"))

stage = ae.geo.stage("stage", material=ae.mat.textured(
    ae.mat.textured(ae.mat.rubber("#333333"), "normal", "fabric_01", scale=4.0),
    "specular_roughness", "fabric_02", uv=True, channel="g",
))
base = ae.geo.subtract(
    "base",
    ae.geo.union("body", ae.geo.cylinder("c1", cm(10), cm(4)), ae.geo.torus("t1", cm(10), cm(1))),
    ae.geo.intersect("cut", ae.geo.sphere("s1", cm(3)), ae.geo.capsule("k1", cm(2), cm(8))),
    material=ae.mat.emissive("#ffaa00", nits=200.0),
)
base = ae.lock(ae.geo.bevel(ae.place_on(base, stage), mm(1)))
logo = ae.recess(ae.geo.text3d("logo", "AE", size=cm(2), depth=mm(3)), base, depth=mm(1), face="front", offset=(cm(0), cm(1)), yaw=deg(10))
bottle = ae.geo.solidify(ae.geo.asset("bottle", "serum_bottle", height=cm(12), material=ae.mat.glass(thin=True), file_materials=True))
bottle = ae.geo.carve_void(bottle, ae.geo.round_box("slot", (cm(1), cm(1), cm(1))), face="top", offset=(cm(1), cm(0)))
spots = ae.tex.ramp(
    ae.tex.blend(
        ae.tex.noise(8.0, detail=4.0, at=ae.tex.moved(by=(1.0, 0.0, 0.0), turn=(deg(0), deg(30), deg(0)), scale=(1.0, 2.0, 1.0))),
        ae.tex.cells(6.0, "f2", at=ae.tex.coords("box")), amount=0.5, mode="overlay",
    ),
    [(0.3, "#102030"), (0.7, "#e0c0a0")],
)
tiles = ae.tex.brick(4.0, a=ae.tex.color("#aa4433"), b=ae.tex.hue(ae.tex.color("#aa4433"), hue=0.52), mortar=0.7)
rough = ae.tex.math("add", ae.tex.checker(10.0, a=0.2, b=ae.tex.value(0.1)), ae.tex.math("multiply", ae.tex.rim(0.3), ae.tex.math("luminance", spots)))
grain = ae.tex.levels(ae.tex.wave(5.0, "rings_y", distortion=3.0), [(0.0, 0.0), (1.0, 0.001)])
swirl = ae.tex.join(ae.tex.part(ae.tex.noise(3.0, colored=True), "r"), 0.0, ae.tex.gradient("spherical"))
wood = ae.mat.vary(ae.mat.vary(ae.mat.vary(ae.mat.skin("#ddaa88"), "base_color", spots), "specular_roughness", rough), "height", grain).replace(height_weight=0.6)
square = [(cm(-1), cm(-1)), (cm(1), cm(-1)), (cm(1), cm(1)), (cm(-1), cm(1))]
shapes = [
    ae.geo.shell(ae.geo.cone("cone", cm(3), cm(5), top=cm(1), material=wood), mm(2)),
    ae.geo.extrude_faces(ae.geo.icosphere("ico", cm(2), 1), ae.tex.noise(20.0), scale=0.5, material=ae.mat.vary(grey, "base_color", tiles)),
    ae.geo.displace(ae.geo.subdivide(ae.geo.lathe("vase", [(cm(0), cm(0)), (cm(2), cm(0)), (cm(1), cm(4)), (cm(0), cm(4))]), 1), swirl, vector=True),
    ae.geo.extrude("plate", square, cm(1), holes=[[(mm(-2), mm(-2)), (mm(2), mm(-2)), (mm(0), mm(3))]], twist=deg(20), taper=0.8),
    ae.geo.tube("handle", [(cm(0), cm(0), cm(0)), (cm(1), cm(2), cm(0)), (cm(0), cm(4), cm(0))], radius=mm(3)),
    ae.geo.tube("horn", [(cm(0), cm(0), cm(0)), (cm(0), cm(4), cm(0))], radius=mm(5), scales=[1.0, 0.2], smooth=False),
    ae.geo.bend(ae.geo.sweep("rail", square, [(cm(0), cm(0), cm(0)), (cm(0), cm(9), cm(0))], scales=[0.5]), deg(40)),
    ae.geo.mirror(ae.geo.twist(ae.geo.loft("loft", [(cm(0), square), (cm(3), square)]), deg(30)), "x"),
    ae.geo.stretch(ae.geo.blob("blob", [(cm(0), cm(0), cm(0)), (cm(2), cm(0), cm(0))], cm(1.5)), y=0.5),
    ae.geo.taper(ae.geo.polyhedron("tetra", [(cm(0), cm(0), cm(0)), (cm(1), cm(0), cm(0)), (cm(0), cm(1), cm(0)), (cm(0), cm(0), cm(1))], [(0, 2, 1), (0, 1, 3), (0, 3, 2), (1, 2, 3)]), 0.5),
    ae.geo.scatter("dots", ae.geo.sphere("dot", mm(1)), over=ae.geo.sphere("under", cm(2)), count=5, size=(0.5, 1.0)),
    ae.geo.asset("face", "head", morphs={"smile": 1.2}),
]
grp = ae.at(ae.geo.group(
    "grp",
    ae.geo.sphere("a", cm(1), material=ae.mat.plastic("#ff0000")),
    ae.geo.sphere("b", cm(1), material=ae.mat.ceramic("#ffffff")),
    material=ae.mat.metal("#888888"),
), (m(0.5), cm(10), cm(0)), (deg(0), rad(0.3), deg(0)))
cam = ae.cam.shot("cam", target=base, azimuth=deg(10), elevation=deg(5), distance=m(1), ortho_height=cm(60), roll=deg(2), shift=(0.1, 0.0))
back = ae.cam.shot("back", target=base, azimuth=deg(180), elevation=deg(20), distance=m(2), lens=mm(35))
title = ae.text.overlay("title", "Hello\nWorld", slot="top_center", align="center", color="#000000")
title = title.replace(color=ae.color.display("#111111"))
drop = ae.motion.cue("drop", at=s(1.5))
grid = ae.motion.beat("grid", bpm=120, offset=ms(100))

scene = ae.scene(
    "main",
    nodes=[stage, base, logo, bottle, grp, *shapes],
    camera=cam,
    views=[back],
    constraints=[
        ae.near(bottle, base, cm(20), priority=0.5), ae.align(bottle, base, axis="z"),
        ae.facing(bottle, toward=base), ae.clearance(bottle, base, min=cm(2)), ae.separate(bottle, base),
        ae.frame(base, slot="third_right", depth="back", size=0.3),
    ],
    overlays=[title],
    markers=[drop, grid],
    motion=ae.seq(
        ae.stagger(ae.motion.spin("sp", bottle, by=deg(90), driver=ae.motion.overshoot(s(1))),
                   ae.motion.turn("tu", grp, start=(deg(10), deg(0), deg(0)), driver=ae.motion.anticipate(s(1), 2.0)),
                   every=ms(200)),
        ae.hold(s(0.5)),
        ae.delay(ae.motion.move("mv", grp, start=(cm(1), cm(2), cm(3))), by=s(0.2)),
        ae.sync(ae.motion.reveal("rv", title, ae.motion.ease(ms(300)), style="wipe", per="word"), drop),
        ae.on_beat(ae.motion.fade("fd", title, start=1.0, end=0.0, driver=ae.motion.ease(ms(500), "linear")), grid, 4),
        ae.motion.follow("fo", bottle, leader=grp),
        ae.motion.keys("ky", grp, position=[(s(0), (cm(0), cm(0), cm(0))), (s(1), (cm(1), cm(0), cm(0)))],
                       rotation=[(s(0), (deg(0), deg(0), deg(0)))], scale=[(s(0), 1.0)], opacity=[(s(1), 0.5)], curve="expo_out"),
        ae.motion.camera_keys("ck", cam, aim=[(s(0), (cm(0), cm(0), cm(0)))], lens=[(s(0), mm(50))], fstop=[(s(0), 2.8)], height=[(s(0), cm(60)), (s(1), cm(50))], bezier=(0.4, 0.0, 0.2, 1.0)),
        ae.motion.light_keys("lk", look.lights[-1], azimuth=[(s(0), deg(5))], elevation=[(s(0), deg(5))], exposure=[(s(0), 1.0)], kelvin=[(s(0), 5000.0)]),
        ae.motion.material_keys("mk", grp, color=[(s(0), ae.color.linear("#ff8800"))], roughness=[(s(0), 0.5)], emission=[(s(0), 0.0)]),
        ae.motion.sky_keys("sk", exposure=[(s(0), 0.0)], rotation=[(s(0), deg(0))], color=[(s(0), ae.color.linear("#202020"))]),
        ae.motion.scale("sc", base, start=0.5),
        ae.motion.dolly("dl", cam, by=cm(-10), driver=ae.motion.spring(s(0.5), 0.6)),
        ae.par(
            ae.motion.rise("ri", logo, by=cm(1)),
            ae.motion.pop("po", bottle),
            ae.motion.orbit("ob", cam, by=deg(30), driver=ae.motion.ease(s(2))),
        ),
    ),
    look=look,
    fps=24, resolution=(1080, 1920), duration=s(10), shutter=deg(90),
)
