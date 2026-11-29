from .pricing import calculate_discount


def audit_discount(price: float, discount: float) -> str:
    calculate_discount(price, discount)
    return 'logged'
