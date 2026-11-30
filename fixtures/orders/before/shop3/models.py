from dataclasses import dataclass
from enum import Enum, auto


class Status(Enum):
    NEW = auto()
    PAID = auto()
    SHIPPED = auto()
    CANCELLED = auto()


class Channel(str, Enum):
    WEB = "web"
    SHOP = "shop"


@dataclass(frozen=True)
class Order:
    status: Status
    total: float
    channel: str = "web"

    def refundable_amount(self) -> float:
        return self.total if self.total > 0 else 0.0
