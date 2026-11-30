def cap(amount: float, limit: float) -> float:
    if amount > limit:
        return limit
    return amount
