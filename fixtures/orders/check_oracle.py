"""Check the orders fixture against CPython: python3 -I check_oracle.py"""
import importlib
import pathlib
import sys

sys.dont_write_bytecode = True

here = pathlib.Path(__file__).resolve().parent
EXPECTED = {
    # (status, channel): (before, after)
    ("SHIPPED", "web"): ("No refund", "Refund WEB"),
    ("PAID", "shop"): ("Refund SHOP", "Refund SHOP"),
    ("PAID", "partner"): ("No refund", "No refund"),
    ("CANCELLED", "web"): ("No refund", "No refund"),
    ("NEW", "web"): ("No refund", "No refund"),
}
ok = True
for i, side in enumerate(["before", "after"]):
    sys.path.insert(0, str(here / side))
    for name in [m for m in sys.modules if m == "shop3" or m.startswith("shop3.")]:
        del sys.modules[name]
    api = importlib.import_module("shop3.api")
    models = importlib.import_module("shop3.models")
    for (status, channel), want in EXPECTED.items():
        got = api.refund_label(getattr(models.Status, status), channel)
        good = got == want[i]
        ok &= good
        print(f"{'ok ' if good else 'BAD'} {side} {status} {channel}: {got!r}")
    statuses = [models.Status.PAID, models.Status.SHIPPED, models.Status.NEW]
    want = [{"refund": 1, "none": 2, "total": 3}, {"refund": 2, "none": 1, "total": 3}][i]
    got = api.refund_summary(statuses, "web")
    ok &= got == want
    print(f"{'ok ' if got == want else 'BAD'} {side} refund_summary: {got!r}")
    order = models.Order(models.Status.SHIPPED, 40.0)
    want = [0.0, 40.0][i]
    got = api.refund_amount(order)
    ok &= got == want
    print(f"{'ok ' if got == want else 'BAD'} {side} refund_amount: {got!r}")
    import datetime
    import decimal
    got = (api.refund_deadline(datetime.date(2024, 1, 31), models.Status.SHIPPED), api.refund_fee(decimal.Decimal("10.10"), models.Status.SHIPPED))
    want = [(datetime.date(2024, 1, 31), decimal.Decimal("0.00")), (datetime.date(2024, 3, 1), decimal.Decimal("0.51"))][i]
    ok &= got == want
    print(f"{'ok ' if got == want else 'BAD'} {side} refund_deadline/refund_fee: {got!r}")
    sys.path.pop(0)
print("PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
