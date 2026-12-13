"""The pictures of the second hold-out corpus that are widgets of Qt
(gen_holdout2_pictures.py runs this, once for each scale of the display):

    python holdout2_qt.py NAMES.json BUILD

draws the widgets of every name in NAMES.json off screen and writes
BUILD/NAME.png with BUILD/NAME.json, the record of what the picture shows.
The places are those the widgets themselves report, in pixels of the
picture. PySide6 is imported from the folder HOLDOUT2_PYDEPS names when the
interpreter has none of its own.
"""

import json
import os
import random
import sys
from pathlib import Path

if os.environ.get("HOLDOUT2_PYDEPS"):
    sys.path.append(os.environ["HOLDOUT2_PYDEPS"])  # after the packages of the interpreter: the folder may hold others too
sys.path.insert(0, str(Path(__file__).parent))

from PySide6 import QtCore, QtGui, QtWidgets  # noqa: E402

import holdout2_words_pictures as w  # noqa: E402

Qt = QtCore.Qt
FAMILIES = ["Yu Gothic UI", "Meiryo UI", "BIZ UDPGothic", "MS UI Gothic", "Segoe UI"]
STYLES = ["Fusion", "Fusion", "windowsvista", "windows11", "Windows"]


def dark_palette():
    p = QtGui.QPalette()
    roles = QtGui.QPalette.ColorRole
    for role, colour in ((roles.Window, "#2d2d30"), (roles.WindowText, "#e6e6e6"), (roles.Base, "#1e1e1e"), (roles.AlternateBase, "#2a2a2c"), (roles.Text, "#e6e6e6"), (roles.Button, "#3a3a3d"), (roles.ButtonText, "#e6e6e6"), (roles.Highlight, "#2a82da"), (roles.HighlightedText, "#ffffff"), (roles.PlaceholderText, "#8f8f8f"), (roles.ToolTipBase, "#3a3a3d"), (roles.ToolTipText, "#e6e6e6"), (roles.Light, "#505053"), (roles.Mid, "#262628"), (roles.Dark, "#19191a")):
        p.setColor(role, QtGui.QColor(colour))
    return p


def warm_palette(style):
    p = style.standardPalette()
    p.setColor(QtGui.QPalette.ColorRole.Window, QtGui.QColor("#f3ede2"))
    p.setColor(QtGui.QPalette.ColorRole.Button, QtGui.QColor("#e9e0d0"))
    return p


class Scene:
    """What is being drawn: the widget at its root, and what its record
    shall tell, with the widgets whose places are asked once it is laid out."""

    def __init__(self, app, rng, styles=STYLES, dark_share=0.4):
        self.app, self.rng = app, rng
        self.style_name = rng.choice(styles)
        style = QtWidgets.QStyleFactory.create(self.style_name)
        app.setStyle(style)
        self.dark = self.style_name == "Fusion" and rng.random() < dark_share
        self.warm = self.style_name == "Fusion" and not self.dark and rng.random() < 0.3
        app.setPalette(dark_palette() if self.dark else warm_palette(style) if self.warm else style.standardPalette())
        self.family, self.px = rng.choice(FAMILIES), rng.choice([13, 14, 15, 16, 17])
        face = QtGui.QFont(self.family)
        face.setPixelSize(self.px)
        app.setFont(face)
        self.root = QtWidgets.QWidget()
        self.root.setAutoFillBackground(True)
        self.texts, self.asked = [], []

    def text(self, text, role, widget=None, rect=None):
        item = {"text": text, "role": role}
        self.texts.append(item)
        if widget is not None:
            self.asked.append((item, widget, rect))
        return item

    def place(self, item, widget, rect=None):
        self.asked.append((item, widget, rect))
        return item

    def label(self, text, role, bold=False, grow=0):
        """A label as wide as its words, so that its place is that of the words."""
        label = QtWidgets.QLabel(text)
        if bold or grow:
            face = label.font()
            face.setBold(bold)
            face.setPixelSize(self.px + grow)
            label.setFont(face)
        label.setSizePolicy(QtWidgets.QSizePolicy.Policy.Fixed, QtWidgets.QSizePolicy.Policy.Fixed)
        self.text(text, role, label)
        return label

    def grab(self, path):
        root = self.root
        root.setAttribute(Qt.WidgetAttribute.WA_DontShowOnScreen)
        root.show()
        self.app.processEvents()
        root.adjustSize()
        self.app.processEvents()
        shot = root.grab()
        shot.save(str(path))
        ratio = shot.devicePixelRatio()
        for item, widget, rect in self.asked:
            rect = rect() if callable(rect) else rect if rect is not None else widget.rect()
            corner = widget.mapTo(root, rect.topLeft())
            item["box"] = [round(corner.x() * ratio), round(corner.y() * ratio), round(rect.width() * ratio), round(rect.height() * ratio)]
        root.close()
        root.deleteLater()
        self.app.processEvents()
        return ratio

    def features(self, **more):
        return {"maker": "qt", "style": self.style_name, "theme": "dark" if self.dark else "warm" if self.warm else "light", "font": self.family, "size": self.px, **more}


def indicator(widget, radio):
    def rect():
        option = QtWidgets.QStyleOptionButton()
        option.initFrom(widget)
        element = QtWidgets.QStyle.SubElement.SE_RadioButtonIndicator if radio else QtWidgets.QStyle.SubElement.SE_CheckBoxIndicator
        return widget.style().subElementRect(element, option, widget)

    return rect


def tick_row(scene, marks, group, choices):
    """A row of radio buttons with the name of what they choose."""
    row = QtWidgets.QWidget()
    line = QtWidgets.QHBoxLayout(row)
    line.setContentsMargins(0, 0, 0, 0)
    on = scene.rng.randrange(len(choices))
    for n, choice in enumerate(choices):
        button = QtWidgets.QRadioButton(choice)
        button.setChecked(n == on)
        line.addWidget(button)
        marks.append(scene.place({"kind": "radio", "checked": n == on, "text": choice}, button, indicator(button, True)))
        scene.text(choice, "label")
    line.addStretch(1)
    return row


def screen(app, rng, name):
    scene = Scene(app, rng)
    title, fields = rng.choice(w.FORMS)
    keep = sorted(rng.sample(range(len(fields)), rng.randrange(3, len(fields) + 1)))
    fields = [fields[i] for i in keep]
    above = rng.random() < 0.3
    container = rng.choice(["plain", "plain", "tabs", "groups"])
    outer = QtWidgets.QVBoxLayout(scene.root)
    edge = rng.choice([12, 16, 22])
    outer.setContentsMargins(edge, edge, edge, edge)
    outer.setSpacing(rng.choice([8, 10, 14]))
    controls, marks = [], []
    placeholder = False
    field_width = rng.choice([220, 260, 300])

    def field(label, kind, values, hint):
        nonlocal placeholder
        item = {"kind": "select" if kind == "combo" else "input", "label": label}
        if kind == "line":
            widget = QtWidgets.QLineEdit()
            value = rng.choice(values)
            if hint and rng.random() < 0.4:
                widget.setPlaceholderText(hint)
                item["text"] = hint  # the grey words an empty field shows are the words in it
                scene.text(hint, "placeholder")
                placeholder = True
            else:
                widget.setText(value)
                item["text"] = value
                scene.text(value, "value")
            if rng.random() < 0.12:
                widget.setEnabled(False)
        elif kind == "combo":
            widget = QtWidgets.QComboBox()
            widget.addItems(values)
            widget.setCurrentIndex(rng.randrange(len(values)))
            item["text"] = widget.currentText()
            scene.text(item["text"], "value")
        elif kind == "spin":
            low, high, unit = values
            widget = QtWidgets.QSpinBox()
            widget.setRange(low, high)
            widget.setSuffix(unit)
            widget.setValue(rng.randrange(low, high + 1))
            item["text"] = widget.text()
            scene.text(item["text"], "value")
        elif kind == "date":
            widget = QtWidgets.QDateEdit(QtCore.QDate(rng.choice([2026, 2027]), rng.randrange(1, 13), rng.randrange(1, 29)))
            widget.setDisplayFormat(rng.choice(["yyyy/MM/dd", "yyyy/MM/dd", "yyyy年M月d日", "yyyy-MM-dd"]))
            item["text"] = widget.text()
            scene.text(item["text"], "value")
        else:
            widget = QtWidgets.QPlainTextEdit()
            widget.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
            widget.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
            widget.setFixedHeight(round(scene.px * rng.choice([3.6, 4.4, 5.2])))
            if rng.random() < 0.4:
                widget.setPlaceholderText(hint)
                item["text"] = hint
                scene.text(hint, "placeholder")
                placeholder = True
            else:
                value = rng.choice(values)
                widget.setPlainText(value)
                item["text"] = value
                scene.text(value, "value")
        widget.setMinimumWidth(field_width if kind in ("line", "plain", "combo") else 120)
        controls.append(scene.place(item, widget))
        return widget

    def form_of(some):
        """The fields `some`, each beside or under its name."""
        if above:
            layout = QtWidgets.QVBoxLayout()
            layout.setSpacing(4)
            for label, kind, values, hint in some:
                layout.addWidget(scene.label(label, "label"))
                layout.addWidget(field(label, kind, values, hint))
                layout.addSpacing(6)
        else:
            layout = QtWidgets.QFormLayout()
            layout.setLabelAlignment(rng.choice([Qt.AlignmentFlag.AlignLeft, Qt.AlignmentFlag.AlignRight]) | Qt.AlignmentFlag.AlignVCenter)
            layout.setHorizontalSpacing(rng.choice([10, 16, 24]))
            layout.setVerticalSpacing(rng.choice([8, 10, 14]))
            for label, kind, values, hint in some:
                layout.addRow(scene.label(label, "label"), field(label, kind, values, hint))
        return layout

    def extras(layout):
        if rng.random() < 0.5:
            group, choices = rng.choice(w.RADIOS)
            row = tick_row(scene, marks, group, choices)
            if isinstance(layout, QtWidgets.QFormLayout):
                layout.addRow(scene.label(group, "label"), row)
            else:
                layout.addWidget(scene.label(group, "label"))
                layout.addWidget(row)
        for text in rng.sample(w.SCREEN_CHECKS, rng.randrange(0, 3)):
            box = QtWidgets.QCheckBox(text)
            box.setChecked(rng.random() < 0.5)
            marks.append(scene.place({"kind": "checkbox", "checked": box.isChecked(), "text": text}, box, indicator(box, False)))
            scene.text(text, "label")
            if isinstance(layout, QtWidgets.QFormLayout):
                layout.addRow("", box)
            else:
                layout.addWidget(box)

    if container == "tabs":
        tabs = QtWidgets.QTabWidget()
        names = rng.choice(w.TABS)
        page = QtWidgets.QWidget()
        layout = form_of(fields)
        extras(layout)
        page.setLayout(layout)
        tabs.addTab(page, names[0])
        for other in names[1:]:
            tabs.addTab(QtWidgets.QWidget(), other)
        bar = tabs.tabBar()
        for n, text in enumerate(names):
            scene.text(text, "nav", bar, (lambda n=n: bar.tabRect(n)))
        outer.addWidget(tabs)
    elif container == "groups":
        cut = max(1, len(fields) // 2)
        heads = rng.sample(w.GROUPS, 2)
        for n, some in enumerate((fields[:cut], fields[cut:])):
            if not some:
                continue
            box = QtWidgets.QGroupBox(heads[n])
            scene.text(heads[n], "group")
            layout = form_of(some)
            if n == 1:
                extras(layout)
            box.setLayout(layout)
            outer.addWidget(box)
    else:
        if rng.random() < 0.6:
            outer.addWidget(scene.label(title, "title", bold=True, grow=rng.choice([3, 5])))
        layout = form_of(fields)
        extras(layout)
        outer.addLayout(layout)
    row = QtWidgets.QHBoxLayout()
    left = rng.random() < 0.25
    if not left:
        row.addStretch(1)
    for n, text in enumerate(rng.choice(w.BUTTONS)):
        button = QtWidgets.QPushButton(text)
        if n == 0 and rng.random() < 0.7:
            button.setDefault(True)
        row.addWidget(button)
        controls.append(scene.place({"kind": "button", "text": text}, button))
        scene.text(text, "button")
    if left:
        row.addStretch(1)
    outer.addLayout(row)
    ratio = scene.grab(name)
    frame = rng.choice([title, title, rng.choice(w.WINDOW_TITLES)]) if rng.random() < 0.5 else None
    truth = {"category": "screen", "kind": ["screen"], "controls": controls, "marks": marks, "texts": scene.texts, "features": scene.features(form="form", labels="above" if above else "left", container=container, placeholder=placeholder, window=bool(frame))}
    return truth, "screen", scene.px * ratio, frame


def dialog(app, rng, name):
    scene = Scene(app, rng)
    title, message, buttons = rng.choice(w.DIALOGS)
    outer = QtWidgets.QVBoxLayout(scene.root)
    outer.setContentsMargins(20, 18, 20, 14)
    outer.setSpacing(16)
    top = QtWidgets.QHBoxLayout()
    top.setSpacing(16)
    pixmap = {"エラー": "SP_MessageBoxCritical", "警告": "SP_MessageBoxWarning", "完了": "SP_MessageBoxInformation"}.get(title, "SP_MessageBoxQuestion")
    icon = QtWidgets.QLabel()
    icon.setPixmap(app.style().standardIcon(getattr(QtWidgets.QStyle.StandardPixmap, pixmap)).pixmap(36, 36))
    top.addWidget(icon, 0, Qt.AlignmentFlag.AlignTop)
    words = QtWidgets.QLabel(message)
    words.setWordWrap(True)
    words.setMinimumWidth(rng.choice([260, 300, 340]))
    scene.text(message, "para", words)
    top.addWidget(words, 1)
    outer.addLayout(top)
    marks = []
    if rng.random() < 0.3:
        text = rng.choice(["次回から表示しない", "今後このメッセージを表示しない", "Don't ask again"])
        box = QtWidgets.QCheckBox(text)
        box.setChecked(rng.random() < 0.4)
        marks.append(scene.place({"kind": "checkbox", "checked": box.isChecked(), "text": text}, box, indicator(box, False)))
        scene.text(text, "label")
        outer.addWidget(box)
    row = QtWidgets.QHBoxLayout()
    row.addStretch(1)
    controls = []
    for n, text in enumerate(buttons):
        button = QtWidgets.QPushButton(text)
        button.setMinimumWidth(88)
        if n == 0:
            button.setDefault(True)
        row.addWidget(button)
        controls.append(scene.place({"kind": "button", "text": text}, button))
        scene.text(text, "button")
    if rng.random() < 0.3:
        row.addStretch(1)
    outer.addLayout(row)
    ratio = scene.grab(name)
    truth = {"category": "screen", "kind": ["screen"], "controls": controls, "marks": marks, "texts": scene.texts, "features": scene.features(form="dialog", window=True)}
    return truth, "screen", scene.px * ratio, title


def table(app, rng, name, n):
    scene = Scene(app, rng, dark_share=0.3)
    kind = ["simple", "totals", "rowgroup", "simple"][n % 4]
    t, numeric = w.make_table(rng, kind)
    grid = t["grid"]
    rows, cols = len(grid) - 1, len(grid[0])
    numbers = rng.random() < 0.5
    lined = rng.random() < 0.8
    striped = rng.random() < 0.4
    view = QtWidgets.QTableWidget(rows, cols)
    view.setHorizontalHeaderLabels(grid[0])
    view.verticalHeader().setVisible(numbers)
    view.setShowGrid(lined)
    view.setAlternatingRowColors(striped)
    view.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
    view.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
    view.setEditTriggers(QtWidgets.QAbstractItemView.EditTrigger.NoEditTriggers)
    view.setFocusPolicy(Qt.FocusPolicy.NoFocus)
    if rng.random() < 0.3:
        face = view.horizontalHeader().font()
        face.setBold(True)
        view.horizontalHeader().setFont(face)
    cells = {}
    for r in range(rows):
        for c in range(cols):
            item = QtWidgets.QTableWidgetItem(grid[r + 1][c])
            if numeric[c]:
                item.setTextAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
            view.setItem(r, c, item)
            cells[(r, c)] = item
    for r, c, rs, cs in t["merges"]:
        view.setSpan(r - 1, c, rs, cs)
    view.setWordWrap(False)
    view.setTextElideMode(Qt.TextElideMode.ElideNone)
    # Each column as wide as its longest words, so that none are cut short.
    body, heading = QtGui.QFontMetrics(view.font()), QtGui.QFontMetrics(view.horizontalHeader().font())
    spanned = {(r - 1, c) for r, c, rs, cs in t["merges"] if cs > 1}
    more_w, more_h = rng.choice([14, 20, 30]), rng.choice([8, 12, 16])
    sort = rng.randrange(cols) if rng.random() < 0.4 else None
    for c in range(cols):
        widest = max([heading.horizontalAdvance(grid[0][c]) + (24 if c == sort else 0)] + [body.horizontalAdvance(grid[r + 1][c]) for r in range(rows) if (r, c) not in spanned])
        view.setColumnWidth(c, widest + more_w)
    for r in range(rows):
        view.setRowHeight(r, body.height() + more_h)
    view.horizontalHeader().setMinimumSectionSize(10)
    view.horizontalHeader().setFixedHeight(heading.height() + more_h + 2)
    if sort is not None:
        view.horizontalHeader().setSortIndicatorShown(True)
        view.horizontalHeader().setSortIndicator(sort, rng.choice([Qt.SortOrder.AscendingOrder, Qt.SortOrder.DescendingOrder]))
    chosen = None
    if rng.random() < 0.5 and not t["merges"]:
        if rng.random() < 0.6:
            view.setSelectionBehavior(QtWidgets.QAbstractItemView.SelectionBehavior.SelectRows)
            view.selectRow(rng.randrange(rows))
            chosen = "row"
        else:
            view.setCurrentCell(rng.randrange(rows), rng.randrange(cols))
            chosen = "cell"
    outer = QtWidgets.QVBoxLayout(scene.root)
    edge = rng.choice([8, 12, 18])
    outer.setContentsMargins(edge, edge, edge, edge)
    if t.get("title"):
        outer.addWidget(scene.label(t["title"], "caption", bold=rng.random() < 0.5))
    else:
        t["title"] = None
    outer.addWidget(view)
    app.processEvents()
    frame = 2 * view.frameWidth()
    width = (view.verticalHeader().width() if numbers else 0) + view.horizontalHeader().length() + frame
    height = view.horizontalHeader().height() + view.verticalHeader().length() + frame
    view.setFixedSize(width, height)
    t["note"] = None
    scene.place(t, view)
    head = view.horizontalHeader()
    for c in range(cols):
        scene.text(grid[0][c], "cell", head.viewport(), (lambda c=c: QtCore.QRect(head.sectionViewportPosition(c), 0, head.sectionSize(c), head.height())))
    side = view.verticalHeader()
    covered = {(r + i, c + j) for r, c, rs, cs in t["merges"] for i in range(rs) for j in range(cs)} - {(r, c) for r, c, _, _ in t["merges"]}
    for r in range(rows):
        if numbers:
            scene.text(str(r + 1), "cell", side.viewport(), (lambda r=r: QtCore.QRect(0, side.sectionViewportPosition(r), side.width(), side.sectionSize(r))))
        for c in range(cols):
            if grid[r + 1][c] and (r + 1, c) not in covered:
                scene.text(grid[r + 1][c], "cell", view.viewport(), (lambda r=r, c=c: view.visualItemRect(cells[(r, c)])))
    ratio = scene.grab(name)
    if numbers:
        # The numbers of the rows are a column of the picture, with an empty corner over it.
        t["grid"] = [[""] + grid[0]] + [[str(r + 1)] + grid[r + 1] for r in range(rows)]
        t["merges"] = [[r, c + 1, rs, cs] for r, c, rs, cs in t["merges"]]
        t["key_cols"] = (t.get("key_cols") or 0) + 1
    t["rules"] = "qt-grid" if lined else "qt-plain"
    truth = {"category": "table", "kind": ["table"] if lined else ["table", "text"], "tables": [t], "texts": scene.texts, "features": scene.features(rules=t["rules"], table_kind=t["kind"], row_numbers=numbers, striped=striped, selected=chosen or "none", sorted=sort is not None)}
    return truth, "plain", scene.px * ratio, None


def marks(app, rng, name):
    scene = Scene(app, rng)
    scene.px = max(scene.px, 15)
    outer = QtWidgets.QVBoxLayout(scene.root)
    edge = rng.choice([14, 18, 24])
    outer.setContentsMargins(edge, edge, edge, edge)
    outer.setSpacing(rng.choice([8, 10, 14]))
    found = []
    outer.addWidget(scene.label(rng.choice(w.LIST_TITLES), "heading", bold=True, grow=3))
    for text in rng.sample(w.CHECKS, rng.randrange(3, 7)):
        box = QtWidgets.QCheckBox(text)
        box.setChecked(rng.random() < 0.5)
        found.append(scene.place({"kind": "checkbox", "checked": box.isChecked(), "text": text}, box, indicator(box, False)))
        scene.text(text, "para")
        outer.addWidget(box)
    for group, choices in rng.sample(w.CHOICES, rng.randrange(0, 3)):
        row = QtWidgets.QHBoxLayout()
        row.addWidget(scene.label(group, "label"))
        row.addSpacing(12)
        row.addWidget(tick_row(scene, found, group, choices), 1)
        outer.addLayout(row)
    ratio = scene.grab(name)
    truth = {"category": "marks", "kind": ["text", "screen"], "marks": found, "texts": scene.texts, "features": scene.features(form="qt-" + scene.style_name.lower())}
    return truth, "plain", scene.px * ratio, None


def text(app, rng, name):
    """A view of a document with headings, paragraphs and a list."""
    scene = Scene(app, rng)
    width = rng.choice([460, 540, 640])
    view = QtWidgets.QTextBrowser()
    view.setFrameShape(QtWidgets.QFrame.Shape.NoFrame)
    view.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
    view.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
    pool = rng.sample(w.JP, 8) if rng.random() < 0.75 else rng.sample(w.EN, 8)
    parts = []
    if rng.random() < 0.7:
        title = rng.choice(w.TITLES)
        scene.text(title, "title")
        parts.append(f"<h2>{title}</h2>")
    for head in rng.sample(w.HEADS, rng.randrange(1, 3)):
        scene.text(head, "heading")
        parts.append(f"<h4>{head}</h4>")
        for _ in range(rng.randrange(1, 3)):
            sentences = [pool.pop() for _ in range(rng.randrange(1, 3))]
            para = "".join(s + (" " if ord(s[0]) < 128 else "") for s in sentences).strip()
            scene.text(para, "para")
            parts.append(f"<p>{para}</p>")
    if rng.random() < 0.5:
        items = rng.sample(w.CHECKS[:18], 3)
        for item in items:
            scene.text(item, "list")
        parts.append("<ul>" + "".join(f"<li>{item}</li>" for item in items) + "</ul>")
    view.setHtml("".join(parts))
    view.document().setDocumentMargin(rng.choice([10, 16, 22]))
    view.setFixedWidth(width)
    view.document().setTextWidth(width)
    view.setFixedHeight(round(view.document().size().height()) + 2)
    outer = QtWidgets.QVBoxLayout(scene.root)
    outer.setContentsMargins(0, 0, 0, 0)
    outer.addWidget(view)
    ratio = scene.grab(name)
    truth = {"category": "text", "kind": ["text"], "texts": scene.texts, "features": scene.features(form="document")}
    return truth, "plain", scene.px * ratio, None


def main():
    names, build = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8")), Path(sys.argv[2])
    app = QtWidgets.QApplication(sys.argv[:1])
    for name in names:
        rng = random.Random("holdout2/" + name)
        n = int(name.rsplit("-", 1)[1])
        shot = build / f"{name}.png"
        try:
            if name.startswith("qt-screen"):
                truth, pool, small, frame = (dialog if n % 4 == 0 else screen)(app, rng, shot)
            elif name.startswith("qt-table"):
                truth, pool, small, frame = table(app, rng, shot, n - 1)
            elif name.startswith("qt-marks"):
                truth, pool, small, frame = marks(app, rng, shot)
            else:
                truth, pool, small, frame = text(app, rng, shot)
        except Exception as error:  # one picture that cannot be drawn does not stop the others
            print(f"FAILED {name}: {type(error).__name__}: {error}")
            continue
        truth.update(pool=pool, small=small, frame=frame)
        (build / f"{name}.json").write_text(json.dumps(truth, ensure_ascii=False), encoding="utf-8")


if __name__ == "__main__":
    main()
