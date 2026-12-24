from dataclasses import dataclass


@dataclass
class Order:
    total: float
    qty: int = 1

    def unit(self) -> float:
        if self.qty <= 0:
            return 0.0
        return self.total / self.qty

    @staticmethod
    def tax(amount: float) -> float:
        return amount * 0.2

    @classmethod
    def empty(cls, qty: int) -> "Order":
        return cls(0.0, qty)


class Cart:
    def __init__(self, limit: int, discount: float = 0.1, label: str = "cart"):
        self.limit = limit
        self.discount = discount
        self.label = label

    def price(self, amount: float) -> float:
        if amount > self.limit:
            return amount * (1 - self.discount)
        return amount


class Remote(dict):
    def fetch(self, n: int) -> int:
        return n + 1


class Count(int):
    def up(self, n: int) -> int:
        return n + 1


def legacy(n: int) -> int:
    return n * 2


def uses_legacy(n: int) -> int:
    return n + 1
