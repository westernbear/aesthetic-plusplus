"""Phone case set in a wall niche, with a Korean headline revealed on the beat."""

import aesthetic as ae
from aesthetic.units import cm, ms, s

look = ae.presets.look(weight=0.5, snap=0.6, drama=0.4, space=0.5)

floor = ae.geo.stage("floor", material=ae.mat.plastic("#eae6df", roughness=0.7))
niche = ae.geo.round_box("niche", size=(cm(14), cm(22), cm(8)), fillet=cm(1))
wall = ae.geo.carve_void(
    ae.place_on(
        ae.geo.round_box("wall", size=(cm(60), cm(50), cm(12)), fillet=cm(0.5), material=ae.mat.plastic("#f4f1ec", roughness=0.8)),
        floor,
    ),
    niche,
    face="front",
)
case = ae.place_on(
    ae.geo.asset("case", "phone_case_clear", height=cm(16), parts={"shell": ae.mat.plastic("#ff6a3d", roughness=0.3)}),
    niche, "bottom",
)
headline = ae.text.overlay("headline", "손에 쥐는 순간, 달라집니다", slot="top_left", size=0.06, weight=700)
sub = ae.text.overlay("sub", "초슬림 하드 케이스", slot="bottom_left", size=0.03, weight=400)
cam = ae.cam.shot("cam", target=case)
music = ae.motion.beat("music", bpm=96)

scene = ae.scene(
    "main",
    nodes=[floor, wall, case],
    camera=cam,
    constraints=[ae.frame(case, slot="third_right", depth="mid", size=0.45), ae.facing(case)],
    overlays=[headline, sub],
    markers=[music],
    motion=ae.par(
        ae.motion.dolly("push", cam, by=cm(25), driver=ae.motion.ease(s(3))),
        ae.on_beat(ae.motion.reveal("title_in", headline, ae.motion.ease(ms(300), "cubic_out"), per="char", every=ms(40)), music, 2),
        ae.on_beat(ae.motion.fade("sub_in", sub, start=0.0, driver=ae.motion.ease(ms(500))), music, 6),
    ),
    look=look,
)
