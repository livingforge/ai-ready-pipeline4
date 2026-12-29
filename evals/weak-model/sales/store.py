"""受注・引当・監査ログの保存先。"""


class OrderStore:
    def __init__(self, orders=()):
        self._orders = {order.order_no: order for order in orders}

    def find(self, order_no):
        """受注を返す。なければ None。"""
        return self._orders.get(order_no)

    def save(self, order):
        self._orders[order.order_no] = order


class AllocationStore:
    def __init__(self):
        self.released = []

    def release(self, order_no, line_no):
        """受注明細の引当を解放する。"""
        self.released.append((order_no, line_no))


class AuditLog:
    def __init__(self):
        self.records = []

    def record(self, staff_cd, operation, order_no, before, after):
        self.records.append((staff_cd, operation, order_no, before, after))
