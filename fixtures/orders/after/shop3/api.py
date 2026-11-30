from . import models
from .rules import can_refund


def refund_label(status: models.Status, channel: str) -> str:
    if can_refund(status, channel):
        return "Refund " + channel.upper()
    return "No refund"
