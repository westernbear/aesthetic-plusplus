from aesthetic import _ir
from aesthetic._ir import Axis, Constraint, Depth, Length, Slot
from aesthetic.geo import Node

_PRIORITY = 1.0


def frame(node: Node, slot: Slot = "center", depth: Depth = "mid", size: float | None = None, priority: float = _PRIORITY) -> Constraint:
    return _ir.Frame(node=node.id, slot=slot, depth=depth, size=size, priority=priority)


def near(a: Node, b: Node, distance: Length, priority: float = _PRIORITY) -> Constraint:
    return _ir.Near(a=a.id, b=b.id, distance=distance, priority=priority)


def align(*nodes: Node, axis: Axis = "x", priority: float = _PRIORITY) -> Constraint:
    return _ir.Align(nodes=tuple(n.id for n in nodes), axis=axis, priority=priority)


def facing(node: Node, toward: Node | None = None, priority: float = _PRIORITY) -> Constraint:
    return _ir.Facing(node=node.id, toward=toward.id if toward else None, priority=priority)


def clearance(a: Node, b: Node, min: Length, priority: float = _PRIORITY) -> Constraint:
    return _ir.Clearance(a=a.id, b=b.id, min=min, priority=priority)


def separate(*nodes: Node, priority: float = _PRIORITY) -> Constraint:
    return _ir.Separate(nodes=tuple(n.id for n in nodes), priority=priority)
