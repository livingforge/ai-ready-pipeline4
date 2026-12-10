//! The confirmation apply records of the candidate it writes to the original:
//! the latest export of the document as it stands, whose layout the reviewer
//! looked at, with what they saw.
use super::*;

impl Store {
    fn confirmation_path(&self, id: &str) -> Result<PathBuf> {
        document_id(id)?;
        under(&self.arp, &format!("cache/confirmations/{id}/layout.json"))
    }

    /// Confirms the latest export of the document `id` as `inspected` finds
    /// it, for the `reviewer` who looked at its layout and found what
    /// `reason` says, and records the confirmation: the candidate's bytes and
    /// its report are returned for apply to write.
    pub(super) fn confirm_export(
        &self,
        id: &str,
        inspected: &Inspection,
        reviewer: &str,
        reason: &str,
        layout_reviewed: bool,
    ) -> Result<(Vec<u8>, Value)> {
        ensure!(
            layout_reviewed,
            "layout is unconfirmed; open the images export rendered (or the exported file), check the changed places and the layout around them, then apply with --layout-reviewed"
        );
        nonempty(reviewer)?;
        nonempty(reason)?;
        let Some((report_path, report_bytes, report)) = self.latest_export(id, inspected)? else {
            anyhow::bail!(
                "no export of {id} as it stands: run `documents export {id} --out .arp/cache/export/<file>` and open the images it renders, then apply"
            );
        };
        let name = report_path.file_name().unwrap().to_string_lossy();
        let candidate = report_path.with_file_name(name.strip_suffix(".report.json").unwrap());
        let bytes = fs::read(&candidate)
            .with_context(|| format!("the export of {id} is gone; export it again"))?;
        ensure!(
            report["output_sha256"] == hash(&bytes).as_str(),
            "{} changed after export; export {id} again",
            candidate.display()
        );
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        ensure!(
            candidate.extension() == source.extension(),
            "candidate format differs from source"
        );
        let plan = self.export(id, None, false)?;
        for field in [
            "changes",
            "formula_changes",
            "operations",
            "unreflected",
            "excluded",
            "omissions",
            "deleted_cells",
        ] {
            ensure!(
                report[field] == plan[field],
                "export report differs from current writeback plan: {field}; export {id} again"
            );
        }
        ensure!(
            report["layout_review_required"] == true,
            "export must be regenerated with layout review metadata"
        );
        if inspected.extraction["parser"]
            .as_str()
            .is_some_and(|parser| parser.contains(";cells/"))
            && array(&plan["operations"])?.is_empty()
        {
            // Scalar writers provide this proof; table-label/structural paths
            // have their own explicit operations and still require visual review.
            let labels = array(&plan["changes"])?.iter().any(|change| {
                let sheet = inspected
                    .extraction
                    .sheets
                    .iter()
                    .find(|sheet| sheet["name"] == change["sheet"]);
                let cell = change["cell"]
                    .as_str()
                    .and_then(|cell| excel::coordinate(cell).ok());
                sheet.zip(cell).is_some_and(|(sheet, (column, row))| {
                    excel::table_label(sheet, column, row).is_ok_and(|label| label.is_some())
                })
            });
            if !labels {
                ensure!(
                    report["non_edit_preservation_verified"] == true,
                    "export lacks non-edit preservation verification; export {id} again"
                );
            }
        }
        let relative = candidate
            .strip_prefix(&self.root)?
            .to_string_lossy()
            .replace('\\', "/");
        let confirmation = json!({"schema_version":"1","document_id":id,"content":inspected.fingerprint,"source_sha256":inspected.meta["source"]["sha256"],"candidate":relative,"output_sha256":report["output_sha256"],"report_sha256":hash(&report_bytes),"reviewer":reviewer,"reason":reason,"layout_status":"confirmed"});
        validate("export-confirmation", &confirmation)?;
        write(&self.confirmation_path(id)?, &confirmation)?;
        Ok((bytes, report))
    }

    /// The report, its bytes and its path, of the latest complete export of
    /// the document `id` that `inspected` finds as it stands, among those in
    /// .arp/cache/export.
    fn latest_export(
        &self,
        id: &str,
        inspected: &Inspection,
    ) -> Result<Option<(PathBuf, Vec<u8>, Value)>> {
        let mut reports = vec![];
        let mut folders = vec![self.arp.join("cache/export")];
        while let Some(folder) = folders.pop() {
            let Ok(entries) = fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    folders.push(path);
                } else if path.to_string_lossy().ends_with(".report.json") {
                    reports.push((entry.metadata()?.modified()?, path));
                }
            }
        }
        // The latest first, and of those written at once, by path.
        reports.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, path) in reports {
            let bytes = fs::read(&path)?;
            let Ok(report) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            if report["written"] == true
                && report["complete"] == true
                && report["document_id"] == id
                && report["content"] == inspected.fingerprint
                && report["source_sha256"] == inspected.meta["source"]["sha256"]
            {
                return Ok(Some((path, bytes, report)));
            }
        }
        Ok(None)
    }
}
