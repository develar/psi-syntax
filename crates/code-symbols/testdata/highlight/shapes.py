"""Shapes and their areas."""

import functools
from dataclasses import dataclass

PI = 3.14159  # close enough


@dataclass(frozen=True)
class Circle:
    """A circle."""

    radius: float
    __slots__ = ("radius",)

    def __init__(self, radius: float = 1.0) -> None:
        self.radius = radius

    @staticmethod
    def unit(scale=2):
        return Circle(radius=scale)

    @property
    def area(self):
        return PI * self.radius ** 2


def describe(shape, *names, **options):
    match shape:
        case Circle(radius=r) if r > 0:
            label = f"circle {r!r:>8} {len(names)=}"
        case _:
            label = "unknown\t{shape}"
    total = sum(x for x in options.values())
    print(label, b"\x00\u0041", r"\d+", total, sep="\n")
    return lambda extra=1: extra + total


@functools.wraps(describe)
def wrapper(type, match=None):
    type = 1
    return type, match
