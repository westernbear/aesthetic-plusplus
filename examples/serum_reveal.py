"""Serum bottle reveal: the camera drifts, and on the music's first hit an image-to-3D bottle
rises onto a pedestal."""

import aesthetic as ae
from aesthetic.units import cm, deg, s

look = ae.presets.hero()

stage = ae.geo.stage("stage", material=ae.mat.plastic("#d9d4cc", roughness=0.6))
pedestal = ae.place_on(
    ae.geo.round_box("pedestal", size=(cm(30), cm(12), cm(30)), fillet=cm(1.5), material=ae.mat.ceramic("#f2efe9")),
    stage,
)
hero = ae.place_on(
    ae.geo.asset(
        "hero",
        "serum_bottle",
        height=cm(14),
        parts={
            "glass": ae.mat.glass(color="#f6e7c8"),
            "liquid": ae.mat.glass(color="#e8b04a", ior=1.4),
            "cap": ae.mat.metal("#c9a86a", roughness=0.2),
        },
    ),
    pedestal,
)
cam = ae.cam.shot("cam", target=hero)
hit = ae.motion.cue("hit", at=s(0.8))

scene = ae.scene(
    "main",
    nodes=[stage, pedestal, hero],
    camera=cam,
    constraints=[ae.frame(hero, slot="third_left", depth="mid", size=0.55)],
    markers=[hit],
    motion=ae.par(
        ae.motion.orbit("drift", cam, by=deg(25), driver=ae.motion.ease(s(4))),
        ae.sync(ae.motion.rise("intro", hero, by=cm(4)), hit),
    ),
    look=look,
)
