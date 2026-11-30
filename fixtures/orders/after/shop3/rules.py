from shop3 import Status


def can_refund(status: Status, channel: str) -> bool:
    if status is Status.CANCELLED:
        return False
    return status in (Status.PAID, Status.SHIPPED) and channel != "partner"
