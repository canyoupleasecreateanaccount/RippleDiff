from .pricing import calculate_discount as discount_amount


def calculate_total(price: float, discount: float) -> float:
    amount = discount_amount(price, discount)
    return price - amount


def create_order(price: float, discount: float) -> float:
    total = calculate_total(price, discount)
    if total > 75:
        shipping = 0
    else:
        shipping = 10
    return total + shipping
