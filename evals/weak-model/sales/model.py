"""受注のデータ。"""

from dataclasses import dataclass, field
from datetime import date, datetime


@dataclass
class OrderDetail:
    line_no: int
    product_cd: str
    quantity: int
    status: str  # 明細ステータス


@dataclass
class Order:
    order_no: str
    order_date: date
    status: str  # 受注ステータス
    updated_at: datetime
    details: list[OrderDetail] = field(default_factory=list)
    cancel_reason: str | None = None
    cancel_note: str | None = None
    canceled_at: datetime | None = None


@dataclass
class CancelResult:
    ok: bool
    message: str | None = None  # 画面に出すメッセージ
