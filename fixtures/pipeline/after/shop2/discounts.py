from .limits import cap


def bulk_discount(amount: float, qty: int) -> float:
    if qty > 10:
        rate = 0.15
    else:
        rate = 0.0
    discounted = amount - amount * rate
    return cap(discounted, 1000.0)
