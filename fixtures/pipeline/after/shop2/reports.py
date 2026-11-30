from .discounts import bulk_discount


def preview(amount: float) -> float:
    return bulk_discount(amount, 1)
