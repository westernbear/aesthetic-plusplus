"""Headphones orbit: headphones pop onto a brushed-metal puck, then the camera turns 120 degrees.
A glass orb holds the foreground plane, against a flat dark surround."""

import aesthetic as ae
from aesthetic.units import cm, deg, mm, s

look = ae.presets.clean().replace(environment=ae.light.flat("#1a1c20"))

stage = ae.geo.stage("stage", material=ae.mat.plastic("#2b2d33", roughness=0.8))
puck = ae.place_on(
    ae.geo.cylinder(
        "puck", radius=cm(14), height=cm(3), fillet=mm(6),
        material=ae.mat.metal("#9aa0a6", roughness=0.35, anisotropy=0.6),
    ),
    stage,
)
headphones = ae.place_on(ae.geo.asset("headphones", "headphones_over_ear", height=cm(20)), puck)
orb = ae.place_on(ae.geo.sphere("orb", radius=cm(5), material=ae.mat.glass(roughness=0.05)), stage)
cam = ae.cam.shot("cam", target=headphones, elevation=deg(12))

scene = ae.scene(
    "main",
    nodes=[stage, puck, headphones, orb],
    camera=cam,
    constraints=[
        ae.frame(headphones, slot="center", depth="mid", size=0.6),
        ae.frame(orb, slot="bottom_left", depth="fore"),
        ae.separate(headphones, orb),
        ae.clearance(orb, puck, min=cm(10)),
    ],
    motion=ae.seq(
        ae.motion.pop("appear", headphones),
        ae.motion.orbit("turn", cam, by=deg(120), driver=ae.motion.ease(s(6), "sine_in_out")),
    ),
    look=look,
)
