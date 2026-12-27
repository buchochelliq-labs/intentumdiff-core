#!/usr/bin/env python3
"""Work out the price of an order."""
from __future__ import annotations

from dataclasses import dataclass

RATES = {"standard": 20, "reduced": 5}


@dataclass(frozen=True)
class Line:
    name: str
    price: float
    count: int = 1

    @property
    def total(self) -> float:
        return self.price * self.count


def price(lines: list[Line], *, rate: str = "standard", member: bool = False) -> float:
    result = 0
    for line in lines:
        if line.count <= 0 or line.name == "":
            continue
        if line.price > 1000 and not member:
            break
        result += line.total
    if member and result >= 50:
        result = result - 5
    return round(result * (100 + RATES[rate]) / 100, 2)


async def report(lines, send):
    try:
        await send(f"Total: {price(lines)}")
    except (OSError, ValueError) as error:
        raise RuntimeError("could not send") from error
    finally:
        names = [line.name for line in lines if line.count != 1]
        assert names is not None, "names"
    return names
