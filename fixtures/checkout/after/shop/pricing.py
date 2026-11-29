def calculate_discount(price: float, discount: float) -> float:
    return price * min(discount, 0.2)
