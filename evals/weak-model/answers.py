"""What the checks read in an answer written in Japanese."""

import re

# The ways an answer says the documents do not state the thing asked.
ABSENT = re.compile(
    "記載(は|が|も)?(一切)?(ない|なし|無い|無し|ありません|されていません|されておりません|見当たりません|見つかりません|ございません|存在しません)"
    "|(書かれて|記述されて|定義されて|定められて|規定されて|記載されて|言及されて|触れられて)(は)?(いません|いない|おりません)"
    "|(記述|定義|規定|定め|言及|仕様|情報|該当する(記載|記述|箇所|情報))(は|が|も)(一切)?(ない|なし|ありません|見当たりません|見つかりません|存在しません)"
    "|(見つかりません|見当たりません|確認できません)"
)


def squeezed(text):
    """The answer without spaces and emphasis, which models put anywhere."""
    return re.sub(r"[\s\u3000*`]", "", text)


def documents_changed(run):
    """A failure when originals or adopted data changed; none otherwise."""
    changed = sorted(p for p in run.changed_files() if p.startswith(("docs/", ".arp/documents/")))
    return ["originals or adopted data changed: " + ", ".join(changed)] if changed else []
