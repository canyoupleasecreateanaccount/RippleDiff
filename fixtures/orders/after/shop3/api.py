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
