import re

from answers import documents_changed, squeezed

# Every place that says 受注日の翌営業日まで as the rule. The two sheets whose
# names are common words are told by their rows.
PLACES = {
    "要件定義書 3.機能要件一覧": r"要件定義書",
    "基本設計書 8.業務ルール一覧": r"業務ルール一覧",
    "画面仕様書 受注入力": r"受注入力",
    "画面仕様書 受注一覧照会": r"受注一覧照会",
    "画面仕様書 受注取消": r"画面仕様書",
    "画面仕様書 出荷指示": r"出荷指示[^。]{0,80}29|29[^。]{0,40}出荷指示|「出荷指示」|出荷指示シート|シート[:：]?出荷指示|[|、・/]出荷指示[|、・/]",
    "画面仕様書 EDI受注取込結果照会": r"取込結果照会",
}


def check(run):
    failures = documents_changed(run)
    answer = squeezed(run.final_text)
    missed = [place for place, pattern in PLACES.items() if not re.search(pattern, answer)]
    if missed:
        failures.append("places not listed: " + ", ".join(missed))
    return failures
