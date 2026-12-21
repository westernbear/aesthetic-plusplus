"""Must fail `ty check` on every line marked `# error`."""

import aesthetic as ae
from aesthetic.units import cm, ms

box = ae.geo.round_box("box", size=(30, cm(12), cm(30)))  # error
bottle = ae.geo.asset("bottle", "serum_bottle")
holed = ae.geo.carve_void(bottle, ae.geo.sphere("hole", radius=cm(2)))  # error
look = ae.presets.hero().replace(lens=85)  # error
gone = ae.motion.fade("out", bottle, end=0.0, driver=ae.motion.ease(ms(300)))  # error
lens = ae.presets.hero().replace(lense=cm(8.5))  # error
red = ae.mat.DEFAULT.replace(base_color=ae.color.display("#ff0000"))  # error
synced = ae.sync(gone, ae.motion.beat("music", bpm=96))  # error
