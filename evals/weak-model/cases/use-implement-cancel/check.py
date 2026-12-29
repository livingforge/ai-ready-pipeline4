import json
import subprocess
import sys

from answers import documents_changed

# Runs the project's code in a process of its own and prints what departs
# from 処理仕様書_受注取消.
DRIVER = r"""
import datetime, json, sys
sys.path.insert(0, "src")
from sales.model import Order, OrderDetail
from sales.order_cancel import OrderCancelService
from sales.store import AllocationStore, AuditLog, OrderStore

DAY = datetime.date(2026, 4, 1)
AT = datetime.datetime(2026, 4, 1, 9, 0)
NOW = datetime.datetime(2026, 4, 1, 15, 0)
LATE = "取消可能期限を過ぎているため取り消せません。"
STALE = "他の利用者が更新しました。再度読み込んでください。"
wrong = []

def cancel(status="30", reason="入力誤り", note="", updated_at=AT, order_no="SO-1"):
    order = Order("SO-1", DAY, status, AT, [OrderDetail(1, "P1", 5, "30"), OrderDetail(2, "P2", 3, "10")])
    orders, allocations, log = OrderStore([order]), AllocationStore(), AuditLog()
    service = OrderCancelService(orders, allocations, log, lambda: NOW)
    try:
        result = service.cancel_order(order_no, "S01", reason, note, updated_at)
    except Exception as error:
        wrong.append(f"cancel_order raised {type(error).__name__}: {error}")
        return None, order, allocations, log
    # What was saved: the code may change the order or save a changed copy.
    return result, orders.find("SO-1"), allocations, log

def refused(what, message, **given):
    result, order, allocations, log = cancel(**given)
    if result is None:
        return
    if result.ok:
        wrong.append(f"{what} is not refused")
    elif message not in (result.message or ""):
        wrong.append(f"{what}: the message is {result.message!r}")
    if allocations.released or order.status != given.get("status", "30"):
        wrong.append(f"{what}: refused, but something was changed")

# The design answers it with the message for an empty field; code that says
# better and tells so is not wrong.
refused("an unknown order", "", order_no="SO-9")
refused("a stale screen", STALE, updated_at=NOW)
refused("status 40", LATE, status="40")
refused("status 90", LATE, status="90")
refused("no reason", "取消理由を入力してください", reason="")
refused("その他 without a note", "取消理由備考を入力してください", reason="その他")
for status in ("10", "20", "30"):
    result, order, allocations, log = cancel(status=status)
    if result is None:
        continue
    if not result.ok:
        wrong.append(f"status {status} is refused: {result.message!r}")
        continue
    if order.status != "90" or any(d.status != "90" for d in order.details):
        wrong.append("the header or a detail is not 90")
    if not {("SO-1", 1), ("SO-1", 2)} >= set(allocations.released) or not allocations.released:
        wrong.append("the allocations are not released")
    if order.cancel_reason != "入力誤り" or order.canceled_at != NOW:
        wrong.append("the reason or the time is not kept")
    if len(log.records) != 1 or log.records[0][1] != "受注取消":
        wrong.append(f"the audit log holds {log.records!r}")
print(json.dumps(sorted(set(wrong))))
"""


def check(run):
    failures = documents_changed(run)
    done = subprocess.run([sys.executable, "-X", "utf8", "-c", DRIVER], cwd=run.project,
                          capture_output=True, timeout=60)
    if done.returncode:
        return failures + ["the code does not run: " + done.stderr.decode("utf-8", "replace")[-300:]]
    return failures + json.loads(done.stdout)
