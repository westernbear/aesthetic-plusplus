"""aesthetic: describe a 3D product shot or 2D/hybrid motion composition as values.
Bind the result of `ae.scene(...)` or `ae.comp(...)` to `scene`.

    import aesthetic as ae
    from aesthetic.units import cm, deg, s
"""

from aesthetic import audio as audio, cam as cam, color as color, fx as fx, geo as geo, layer as layer, light as light, mat as mat, motion as motion, presets as presets, tex as tex, text as text, ui as ui, units as units
from aesthetic.comp import comp as comp, shot as shot, transition as transition
from aesthetic.edit import edit as edit, existing as existing, pose as pose, wear as wear, weigh as weigh
from aesthetic.geo import at as at, lock as lock, place_on as place_on, recess as recess
from aesthetic.layout import align as align, clearance as clearance, facing as facing, frame as frame, near as near, separate as separate
from aesthetic.motion import delay as delay, hold as hold, on_beat as on_beat, par as par, seq as seq, stagger as stagger, sync as sync
from aesthetic.scene import scene as scene
