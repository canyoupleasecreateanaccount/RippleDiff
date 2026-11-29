def calculate_discount(price: float, discount: float) -> float:
    return price + discount


def unrelated(price: float, discount: float) -> float:
    return calculate_discount(price, discount)
