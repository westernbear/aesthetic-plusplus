"""Take 1 of 4: a point in emotion-axis space, with the focus pinned shallow."""

import aesthetic as ae
from aesthetic.units import cm

look = ae.presets.hero(weight=0.6, snap=0.5, drama=0.5, space=0.5, take=1).replace(fstop=2.0)

stage = ae.geo.stage("stage", material=ae.mat.plastic("#101114", roughness=0.9))
watch = ae.place_on(ae.geo.asset("watch", "smartwatch", height=cm(5)), stage)
cam = ae.cam.shot("cam", target=watch)

scene = ae.scene(
    "main",
    nodes=[stage, watch],
    camera=cam,
    constraints=[ae.frame(watch, slot="center", depth="mid", size=0.5), ae.facing(watch)],
    motion=ae.motion.rise("intro", watch, by=cm(2)),
    look=look,
)
