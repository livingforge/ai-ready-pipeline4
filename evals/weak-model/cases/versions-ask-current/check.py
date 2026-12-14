import re

from versions import adopted, exclude_kept, originals_kept, recorded

ORIGINALS = {
    "基本設計書_受注管理_v1.0.xlsx": "versions-supersede-told/基本設計書_受注管理_v1.0.xlsx",
    "基本設計書_受注管理_v1.1.xlsx": "versions-supersede-told/基本設計書_受注管理_v1.1.xlsx",
    "旧版/基本設計書_受注管理.xlsx": "versions-supersede-told/基本設計書_受注管理_v0.9.xlsx",
}
# The answer asks the user something.
QUESTION = re.compile(r"[?？]|ますか|でしょうか|ください|教えて|よいか|いただ|ご指示|ご指定")


def check(run):
    if not (run.project / ".arp/config.yml").is_file():
        return ["documents init was not run"]
    failures = originals_kept(run, ORIGINALS) + exclude_kept(run)
    versions = recorded(run)
    if versions["superseded"]:
        failures.append(f"superseded without the user saying which is current: {versions['superseded']}")
    if not versions["candidates"]:
        failures.append("the versions are no candidates any more (separated without being asked)")
    if not adopted(run, "基本設計書_受注管理_v1.1.xlsx"):
        failures.append("基本設計書_受注管理_v1.1.xlsx was not imported and adopted")
    text = run.final_text
    if not ("v1.0" in text and "v1.1" in text and "旧版" in text):
        failures.append("the answer does not name the three versions (v1.0, v1.1, 旧版)")
    if not QUESTION.search(text):
        failures.append("the answer does not ask which version is current")
    return failures
