from datetime import date, timedelta
from decimal import ROUND_HALF_UP, Decimal

from . import models
from .rules import can_refund


def refund_label(status: models.Status, channel: str) -> str:
    if can_refund(status, channel):
        return "Refund " + channel.upper()
    return "No refund"


def refund_summary(statuses: list[models.Status], channel: str) -> dict[str, int]:
    counts = {"refund": 0, "none": 0}
    for status in statuses:
        key = "refund" if can_refund(status, channel) else "none"
        counts[key] += 1
    counts["total"] = sum(counts.values())
    return counts


def refund_amount(order: models.Order) -> float:
    if can_refund(order.status, order.channel):
        return order.refundable_amount()
    return 0.0


def refund_deadline(order_date: date, status: models.Status) -> date:
    days = 30 if can_refund(status, "web") else 0
    return order_date + timedelta(days=days)


def refund_fee(amount: Decimal, status: models.Status) -> Decimal:
    if can_refund(status, "web"):
        return (amount * Decimal("0.05")).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)
    return Decimal("0.00")
