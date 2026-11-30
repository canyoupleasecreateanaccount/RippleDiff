from .pricing import subtotal
from .discounts import bulk_discount


def place_order(qty: int, price: float) -> float:
    amount = subtotal(qty, price)
    total = bulk_discount(amount, qty)
    if total > 500:
        shipping = 0
    else:
        shipping = 25
    return total + shipping
