from enum import Enum, auto


class Status(Enum):
    NEW = auto()
    PAID = auto()
    SHIPPED = auto()
    CANCELLED = auto()


class Channel(str, Enum):
    WEB = "web"
    SHOP = "shop"
