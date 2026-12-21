"""Units. Always call one: cm(30), deg(25), s(1.2). A bare number where a unit is expected is a type error."""

import math

from aesthetic._ir import Angle, Duration, Length


def m(v: float) -> Length:
    return Length(float(v))


def cm(v: float) -> Length:
    return Length(v / 100)


def mm(v: float) -> Length:
    return Length(v / 1000)


def deg(v: float) -> Angle:
    return Angle(math.radians(v))


def rad(v: float) -> Angle:
    return Angle(float(v))


def s(v: float) -> Duration:
    return Duration(float(v))


def ms(v: float) -> Duration:
    return Duration(v / 1000)
