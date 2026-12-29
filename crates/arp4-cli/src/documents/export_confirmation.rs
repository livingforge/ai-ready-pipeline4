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
        form_differences_accepted: bool,
    ) -> Result<(Vec<u8>, Value)> {
        if !layout_reviewed {
            return Err(Rejection(json!({"code":"layout_unconfirmed","message":
                "layout is unconfirmed; open the images export rendered (or the exported file), check the changed places and the layout around them, then apply with --layout-reviewed"
            }))
            .into());
        }
        nonempty("--reviewer", reviewer, "who looked at the layout")?;
        let Some((report_path, report_bytes, report)) = self.latest_export(id, inspected)? else {
            let export = suggest(
                "documents export",
                &[id],
                "--reviewer <your-own-name> --out",
            );
            return Err(Rejection(json!({"code":"not_exported","message":format!(
                "no export of {id} as it stands: run `{export}` and open the images it renders, then apply"
            ),"next_actions":[export]}))
            .into());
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
        if let Some(differences) = report["form_differences"]
            .as_array()
            .filter(|differences| !differences.is_empty() && !form_differences_accepted)
        {
            let message = format!(
                "the export no longer keeps the form of the original in {}: put them right and export again. {} Only when the user asked for that difference, apply with --form-differences-accepted and say so in --reason",
                if differences.len() == 1 {
                    "1 place".to_owned()
                } else {
                    format!("{} places", differences.len())
                },
                super::export::form_remedies(differences),
            );
            return Err(Rejection(
                json!({"code":"form_differs","message":message,"form_differences":differences}),
            )
            .into());
        }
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
        self.export_reported(id, &inspected.fingerprint, |report| {
            report["complete"] == true
                && report["source_sha256"] == inspected.meta["source"]["sha256"]
        })
    }

    /// Whether the original of the document `id` with the hash `sha` is an
    /// export of the document as it stands, put in its place without apply.
    pub(super) fn original_is_export(&self, id: &str, sha: &str) -> Result<bool> {
        let Some(content) = self.fingerprint(&self.document(id)?)? else {
            return Ok(false);
        };
        let export = self.export_reported(id, &content, |report| report["output_sha256"] == sha)?;
        Ok(export.is_some())
    }

    /// The path, the bytes and the report, of the latest export of the
    /// document `id` with the `content` whose report `is` one asked for,
    /// among those in .arp/cache/export.
    fn export_reported(
        &self,
        id: &str,
        content: &str,
        is: impl Fn(&Value) -> bool,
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
                && report["document_id"] == id
                && report["content"] == content
                && is(&report)
            {
                return Ok(Some((path, bytes, report)));
            }
        }
        Ok(None)
    }
}
