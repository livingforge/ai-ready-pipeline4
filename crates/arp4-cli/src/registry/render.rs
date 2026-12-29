use super::*;
use crate::data::{move_path, told_first};

pub fn summary(r: &Registry) -> Result<Value> {
    let mut categories = BTreeMap::<String, usize>::new();
    let mut statuses = BTreeMap::<String, usize>::new();
    for e in r.entries.values() {
        *categories
            .entry(serde_json::to_value(&e.category)?.as_str().unwrap().into())
            .or_default() += 1;
        *statuses
            .entry(serde_json::to_value(&e.status)?.as_str().unwrap().into())
            .or_default() += 1;
    }
    let h = &r.manifest.last_change;
    Ok(
        json!({"revision":r.manifest.revision,"base_hash":fingerprint(r)?,"items":r.entries.len(),"categories":categories,"statuses":statuses,"open_issues":r.manifest.open_issues,"conflict_candidates":conflicts(r,false),"last_change":{"actor":h.actor,"changed":h.changed.len(),"impacted":h.impacted.len(),"approved":h.approved.len()}}),
    )
}
pub(super) fn md(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('#', "\\#")
        .replace('*', "\\*")
        .replace('_', "\\_")
        .replace('`', "\\`")
}

/// Each snapshot's sources by ID, with the input holding them.
type SourceIndex<'a> = BTreeMap<&'a str, BTreeMap<&'a str, (&'a spec::Source, &'a spec::Input)>>;

fn source_index(inputs: &BTreeMap<String, spec::Input>) -> SourceIndex<'_> {
    inputs
        .iter()
        .map(|(snapshot, input)| {
            (
                snapshot.as_str(),
                input
                    .sources
                    .iter()
                    .map(|source| (source.id.as_str(), (source, input)))
                    .collect(),
            )
        })
        .collect()
}

fn render_entry_table(e: &Entry, sources: &SourceIndex<'_>) -> Result<String> {
    // As when collecting the evidence's sources into a map, the last snapshot
    // wins when the same source ID occurs in more than one snapshot.
    let mut seen = BTreeSet::new();
    let snapshots: Vec<_> = e
        .evidence
        .iter()
        .rev()
        .filter(|evidence| seen.insert(evidence.snapshot.as_str()))
        .map(|evidence| &sources[evidence.snapshot.as_str()])
        .collect();
    if let [sources] = snapshots.as_slice() {
        return spec::render_table(&e.value, |id| sources.get(id).copied());
    }
    // A table spanning snapshots merges each distinct source list once, rather
    // than searching every snapshot again for every cell.
    let mut combined = BTreeMap::new();
    for sources in snapshots {
        for (&id, &source) in sources {
            combined.entry(id).or_insert(source);
        }
    }
    spec::render_table(&e.value, |id| combined.get(id).copied())
}

/// Refuses the folder `out` of an earlier view where writing another over it
/// would lose something: a file no render wrote, or one edited since. A file
/// missing from it loses nothing.
fn check_replaceable(out: &Path) -> Result<()> {
    const RECEIPT: &str = "generated.json";
    let mut actual = crate::data::files(out)?;
    let Some(receipt) = actual.remove(RECEIPT) else {
        ensure!(
            actual.is_empty(),
            "{} holds files and no {RECEIPT}, which tells the files a render wrote; the folder is a cache: move a file of your own out of it, delete the folder, and render again",
            out.display()
        );
        return Ok(());
    };
    let receipt: BTreeMap<String, String> = crate::data::read_as(&receipt).with_context(|| {
        format!(
            "{} is not as a render wrote it; delete the folder, which is a cache, and render again",
            receipt.display()
        )
    })?;
    let mut own = vec![];
    let mut edited = vec![];
    for (name, path) in &actual {
        match receipt.get(name) {
            None => own.push(name.as_str()),
            Some(expected) if hash(&fs::read(path)?) != *expected => edited.push(name.as_str()),
            Some(_) => {}
        }
    }
    let mut kept = vec![];
    for (names, what) in [(own, "not written by a render"), (edited, "edited since")] {
        if !names.is_empty() {
            const NAMED: usize = 10;
            let more = names.len().saturating_sub(NAMED);
            kept.push(format!(
                "{what}: {}{}",
                names[..names.len() - more].join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            ));
        }
    }
    ensure!(
        kept.is_empty(),
        "{} holds files a render would lose ({}); move them out of the folder, or delete them, and render again",
        out.display(),
        kept.join("; ")
    );
    Ok(())
}

pub fn render(r: &Registry, out: &Path) -> Result<()> {
    validate(r)?;
    let inputs = r
        .inputs
        .iter()
        .map(|(k, v)| Ok((k.clone(), serde_json::from_value::<spec::Input>(v.clone())?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let sources = source_index(&inputs);
    check_replaceable(out)?;
    let destination = out;
    let parent = out.parent().context("view has no parent")?;
    // The view is .arp/cache/registry: a failed render leaves no empty cache.
    let boundary = parent.parent().context("view has no project folder")?;
    let stage = crate::data::Stage::new_in(parent, boundary)?;
    let ready = stage.path().join("ready");
    let out = ready.as_path();
    let mut files = BTreeMap::new();
    let mut index = format!(
        "# {} — 設計・要件台帳\n\n版: {} / 正本ハッシュ: `{}`\n\nこの文書は正本 records/*.json からの生成物です。変更は registry apply で現在版を更新し、過去版はGitで管理します。\n提案は承認済み仕様ではありません。引用・AIレビューは内容の正しさを保証しません。\n\n",
        md(&r.manifest.project),
        r.manifest.revision,
        fingerprint(r)?
    );
    index.push_str(&format!(
        "承認済み: {} / 提案: {} / 廃止: {}\n\n",
        r.entries
            .values()
            .filter(|e| e.status == Status::Approved)
            .count(),
        r.entries
            .values()
            .filter(|e| e.status == Status::Proposed)
            .count(),
        r.entries
            .values()
            .filter(|e| e.status == Status::Retired)
            .count()
    ));
    let candidates = conflicts(r, false);
    if !candidates.is_empty() {
        index.push_str("## 要確認の値の不一致\n\n");
        for group in candidates {
            let links = group
                .iter()
                .map(|id| {
                    format!(
                        "[{}](modules/{}.md#{})",
                        id,
                        r.entries[id].module,
                        id.to_lowercase()
                    )
                })
                .collect::<Vec<_>>();
            index.push_str(&format!("- {}\n", links.join(", ")));
        }
        index.push('\n');
    }
    if !r.manifest.open_issues.is_empty() {
        index.push_str("## 未解決事項\n\n");
        for issue in &r.manifest.open_issues {
            index.push_str(&format!("- {}\n", md(issue)));
        }
        index.push('\n');
    }
    let mut trace = String::from("# 要件と仕様の対応\n\n");
    let mut specifications_by_requirement = BTreeMap::<&str, Vec<&Entry>>::new();
    for entry in r.entries.values().filter(|e| e.status != Status::Retired) {
        for requirement in &entry.requirements {
            specifications_by_requirement
                .entry(requirement)
                .or_default()
                .push(entry);
        }
    }
    for req in r
        .entries
        .values()
        .filter(|e| e.category == Category::Requirement && e.status != Status::Retired)
    {
        let specs: Vec<_> = specifications_by_requirement
            .get(req.id.as_str())
            .into_iter()
            .flatten()
            .map(|e| {
                format!(
                    "[{}](../modules/{}.md#{})",
                    e.id,
                    e.module,
                    e.id.to_lowercase()
                )
            })
            .collect();
        trace.push_str(&format!(
            "- [{} {}](../modules/{}.md#{}): {}\n",
            req.id,
            md(&req.name),
            req.module,
            req.id.to_lowercase(),
            if specs.is_empty() {
                "対応仕様なし".into()
            } else {
                specs.join(", ")
            }
        ));
    }
    trace.push_str("\n## 対応要件が未登録の仕様\n\n");
    for e in r.entries.values().filter(|e| {
        e.category == Category::Specification
            && e.status != Status::Retired
            && e.requirements.is_empty()
    }) {
        trace.push_str(&format!(
            "- [{} {}](../modules/{}.md#{}): {}\n",
            e.id,
            md(&e.name),
            e.module,
            e.id.to_lowercase(),
            md(e.rationale.as_deref().unwrap_or("未記載"))
        ));
    }
    // What the requirements retired leave: these links are to be changed.
    let mut orphaned = String::new();
    for e in r
        .entries
        .values()
        .filter(|e| e.status != Status::Retired && !e.requirements.is_empty())
    {
        let retired = |id: &String| r.entries[id].status == Status::Retired;
        if e.requirements.iter().all(retired) {
            let link = |e: &Entry| {
                format!(
                    "[{} {}](../modules/{}.md#{})",
                    e.id,
                    md(&e.name),
                    e.module,
                    e.id.to_lowercase()
                )
            };
            let requirements: Vec<_> = e
                .requirements
                .iter()
                .map(|id| link(&r.entries[id]))
                .collect();
            orphaned.push_str(&format!("- {}: {}\n", link(e), requirements.join(", ")));
        }
    }
    if !orphaned.is_empty() {
        trace.push_str(&format!(
            "\n## 廃止された要件だけを参照する項目\n\n参照先を現在の要件へ変更するか、項目を廃止してください。\n\n{orphaned}"
        ));
    }
    for (module, title) in &r.manifest.modules {
        let entries: Vec<_> = r.entries.values().filter(|e| &e.module == module).collect();
        if entries.is_empty() {
            continue;
        }
        index.push_str(&format!(
            "- [{}](modules/{}.md)（{}項目）\n",
            md(title),
            module,
            entries.len()
        ));
        let mut body = format!("# {}\n\n[目次](../README.md)\n\n", md(title));
        let mut evidence = format!("# {} — 根拠\n\n", md(title));
        for (heading, status, design) in [
            ("承認済み要件・仕様", Status::Approved, true),
            ("提案中の要件・仕様", Status::Proposed, true),
            ("実績・試算・参考情報", Status::Proposed, false),
            ("廃止", Status::Retired, false),
        ] {
            body.push_str(&format!("## {heading}\n\n"));
            for e in &entries {
                let is_design =
                    matches!(e.category, Category::Requirement | Category::Specification);
                let include = if status == Status::Retired {
                    e.status == Status::Retired
                } else if !design {
                    !is_design && e.status != Status::Retired
                } else {
                    is_design && e.status == status
                };
                if !include {
                    continue;
                }
                body.push_str(&format!(
                    "<a id=\"{}\"></a>\n\n### {} {}\n\n分類: {} / 状態: {}\n\n{}\n\n",
                    e.id.to_lowercase(),
                    e.id,
                    md(&e.name),
                    match e.category {
                        Category::Requirement => "要件",
                        Category::Specification => "仕様",
                        Category::Observation => "実績",
                        Category::Estimate => "試算",
                        Category::Reference => "参考",
                    },
                    match e.status {
                        Status::Proposed => "提案",
                        Status::Approved => "承認済み",
                        Status::Retired => "廃止",
                    },
                    md(&e.statement)
                ));
                body.push_str(&format!(
                    "対象: {} / 属性: {}\n\n条件: {} / 値: {}\n\n",
                    md(&e.subject),
                    md(&e.property),
                    md(e.condition.text()),
                    md(&e.value.display())
                ));
                if matches!(&e.value, AtomicValue::Table { .. }) {
                    body.push_str(&render_entry_table(e, &sources)?);
                }
                if !e.acceptance.is_empty() {
                    body.push_str("受入条件:\n\n");
                    for a in &e.acceptance {
                        body.push_str(&format!("- {}\n", md(a)));
                    }
                } else if is_design {
                    body.push_str("受入条件: 未整備（承認前に設定が必要）\n");
                }
                if e.requirements.is_empty() && e.related.is_empty() {
                    body.push_str("\n関連項目: 未登録\n");
                } else {
                    body.push_str("\n関連:\n\n");
                }
                for id in e.requirements.iter().chain(&e.related) {
                    let t = &r.entries[id];
                    body.push_str(&format!(
                        "- [{} {}]({}.md#{}){}\n",
                        id,
                        md(&t.name),
                        t.module,
                        id.to_lowercase(),
                        if t.status == Status::Retired {
                            "（廃止）"
                        } else {
                            ""
                        }
                    ));
                }
                body.push_str(&format!(
                    "\n[根拠・分類理由](../evidence/{}.md#{})\n\n",
                    module,
                    e.id.to_lowercase()
                ));
            }
        }
        for e in entries {
            evidence.push_str(&format!(
                "<a id=\"{}\"></a>\n\n## {} {}\n\n分類理由: {}\n\n元の照合手順: {}\n\n",
                e.id.to_lowercase(),
                e.id,
                md(&e.name),
                md(e.rationale.as_deref().unwrap_or("未記載")),
                md(e.verification
                    .as_deref()
                    .unwrap_or("未記載（検証済みを意味しない）"))
            ));
            if e.evidence.is_empty() {
                evidence.push_str(
                    "直接記述した判断。原資料の引用なし。変更履歴の担当者と理由を参照。\n\n",
                );
            }
            for ev in &e.evidence {
                let (s, _) = sources[ev.snapshot.as_str()][ev.span.source.as_str()];
                let location = s
                    .context
                    .as_ref()
                    .map(|c| format!("{}!{}", c.sheet, c.cell))
                    .unwrap_or(s.location.clone());
                evidence.push_str(&format!(
                    "- {} {} [{}..{}]: {}（入力 `{}`）\n",
                    md(&s.document),
                    md(&location),
                    ev.span.start,
                    ev.span.end,
                    md(&ev.span.quote),
                    ev.snapshot
                ));
            }
            evidence.push('\n');
        }
        files.insert(format!("modules/{module}.md"), body.into_bytes());
        files.insert(format!("evidence/{module}.md"), evidence.into_bytes());
    }
    index.push_str("\n- [要件と仕様の対応](appendices/traceability.md)\n- [現在の変更理由](appendices/change.json)\n- [状態集計](appendices/status.json)\n\n引用原文と判断は正本の evidence/ と archive/ に保存しています。過去版はGitで確認します。\n");
    files.insert("README.md".into(), index.into_bytes());
    files.insert("appendices/traceability.md".into(), trace.into_bytes());
    files.insert(
        "appendices/change.json".into(),
        bytes(&r.manifest.last_change)?,
    );
    files.insert("appendices/status.json".into(), encoded(&summary(r)?));
    fs::create_dir(out)?;
    for folder in ["modules", "evidence", "appendices"] {
        fs::create_dir(out.join(folder))?;
    }
    let receipt: BTreeMap<_, _> = files
        .iter()
        .map(|(name, contents)| (name.clone(), hash(contents)))
        .collect();
    for (name, contents) in files {
        fs::write(out.join(name), contents)?;
    }
    fs::write(out.join("generated.json"), bytes(&receipt)?)?;
    let backup = stage.path().join("previous");
    if destination.exists() {
        move_path(destination, &backup, "set the earlier output aside")?;
    }
    if let Err(error) = move_path(out, destination, "put the output in place") {
        if backup.exists()
            && let Err(restore) = move_path(&backup, destination, "put the earlier output back")
        {
            let recovery = stage.keep();
            return Err(told_first(
                error,
                &format!(
                    "{restore:#}; the earlier output is in {}",
                    recovery.display()
                ),
            ));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_fixture(count: usize) -> (Entry, BTreeMap<String, spec::Input>) {
        let sources: Vec<_> = (0..count).map(|index| json!({
            "id":format!("s{index}"),"document":"doc","location":format!("/cell/{index}"),"text":"文😀",
            "context":{"sheet":"S","cell":format!("A{}",index+1),"row":index+1,"column":1,"number_format":"General"}
        })).collect();
        let spans: Vec<_> = (0..count)
            .map(|index| json!({"source":format!("s{index}"),"start":0,"end":2,"quote":"文😀"}))
            .collect();
        let entry = serde_json::from_value(json!({
            "id":"SPEC-000001","name":"table","category":"specification","module":"test","status":"proposed",
            "subject":"table","property":"grid","condition":{"basis":"unspecified"},
            "value":{"kind":"table","title":[],"description":[],"cells":spans,"notes":[]},
            "statement":"table","acceptance":[],"requirements":[],"related":[],"approval":null,
            "evidence":spans.iter().map(|span|json!({"snapshot":"snapshot","span":span})).collect::<Vec<_>>()
        })).unwrap();
        let input = serde_json::from_value(json!({"schema_version":1,"structure_requirements":{},"revisions":{"doc":"revision"},"sources":sources,"warnings":[]})).unwrap();
        (entry, BTreeMap::from([("snapshot".into(), input)]))
    }

    /// A view another program holds a file of is left as it is, and rendered
    /// again once the file is let go.
    #[cfg(windows)]
    #[test]
    fn a_view_held_open_is_told_as_in_use_and_kept() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let view = temp.path().join("cache/registry");
        let r = crate::registry::tests::with_authored();
        render(&r, &view).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(view.join("README.md"))
            .unwrap();
        let error = render(&r, &view).unwrap_err();
        assert_eq!(
            crate::data::rejection(&error).unwrap()["code"],
            "file_in_use",
            "{error:#}"
        );
        assert!(view.join("generated.json").is_file());
        drop(held);
        render(&r, &view).unwrap();
        assert_eq!(fs::read_dir(temp.path().join("cache")).unwrap().count(), 1);
    }

    #[test]
    fn table_sources_keep_snapshot_precedence_and_missing_source_errors() {
        let (mut entry, mut inputs) = table_fixture(2);
        let (_, mut additional) = table_fixture(1);
        let mut alternate = additional.remove("snapshot").unwrap();
        alternate.sources[0].context.as_mut().unwrap().row = 7;
        inputs.insert("alternate".into(), alternate);
        entry.evidence.push(
            serde_json::from_value(json!({
                "snapshot":"alternate","span":{"source":"s0","start":0,"end":2,"quote":"文😀"}
            }))
            .unwrap(),
        );
        let output = render_entry_table(&entry, &source_index(&inputs)).unwrap();
        assert!(output.contains("| 7 | 文😀 |"));
        assert!(output.contains("| 2 | 文😀 |"));
        assert!(!output.contains("| 1 | 文😀 |"));
        // The last occurrence of a repeated snapshot still determines precedence.
        entry.evidence.swap(1, 2);
        let output = render_entry_table(&entry, &source_index(&inputs)).unwrap();
        assert!(output.contains("| 1 | 文😀 |"));
        assert!(!output.contains("| 7 | 文😀 |"));
        inputs.get_mut("snapshot").unwrap().sources.pop();
        assert!(
            render_entry_table(&entry, &source_index(&inputs))
                .unwrap_err()
                .to_string()
                .contains("missing original table source")
        );
    }

    #[test]
    #[ignore = "manual registry table render performance measurement"]
    fn measure_table_sources() {
        use std::time::Instant;
        for count in [500, 2_000] {
            let (entry, inputs) = table_fixture(count);
            let mut durations = Vec::new();
            let mut digest = String::new();
            for _ in 0..5 {
                let start = Instant::now();
                let sources = source_index(&inputs);
                let output = render_entry_table(&entry, &sources).unwrap();
                durations.push(start.elapsed().as_secs_f64() * 1000.0);
                digest = hash(output.as_bytes());
            }
            durations.sort_by(f64::total_cmp);
            eprintln!(
                "table_sources count={count} median_ms={:.3} sha256={digest}",
                durations[2]
            );
        }
    }
}
