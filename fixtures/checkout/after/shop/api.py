from .orders import create_order
from .external import get_fee


def checkout(price: float, discount: float) -> float:
    return create_order(price, discount) + get_fee()
