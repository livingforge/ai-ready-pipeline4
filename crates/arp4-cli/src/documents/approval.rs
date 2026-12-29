//! A person's approval of writing a document's edits to its original, which
//! `documents apply` needs where `apply_approval` of the project
//! configuration is `person`.
//!
//! An approval names the content it was given for, so an edit made after it
//! leaves the document unapproved, and it is spent by the apply it allows.

use super::*;
use crate::data::Rejection;

impl Store {
    /// Where the approval of the document `id` is kept.
    fn approval_path(&self, id: &str) -> Result<PathBuf> {
        under(
            &self.arp,
            &format!("approvals/{}.json", hash(id.as_bytes())),
        )
    }

    /// Records that `approved_by` approves writing the reviewed edits of the
    /// document `id`, as they are now, to its original.
    pub fn approve(&self, id: &str, approved_by: &str) -> Result<Value> {
        nonempty(
            "--approved-by",
            approved_by,
            "the name of the person who approves",
        )?;
        self.ensure_exportable(id)?;
        let inspected = self.inspect(&self.document(id)?, true)?;
        self.ensure_original(&inspected)?;
        let approved_at_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let approval = json!({
            "schema_version": "1",
            "document_id": id,
            "content": inspected.fingerprint,
            "approved_by": approved_by,
            "approved_at_unix": approved_at_unix,
        });
        let path = self.approval_path(id)?;
        fs::create_dir_all(path.parent().context("approval folder")?)?;
        write(&path, &approval)?;
        // Read back through the contract, as apply reads it.
        read(&path, Some("apply-approval"))?;
        Ok(json!({
            "state": "approved",
            "document_id": id,
            "approved_by": approved_by,
            "source": inspected.meta["source"]["path"],
        }))
    }

    /// Refuses unless a person approved writing the content `fingerprint` of
    /// the document `id`, where the project asks for a person's approval.
    pub(super) fn ensure_approved(&self, id: &str, fingerprint: &str) -> Result<()> {
        if self.apply_approval()? != crate::project::ApplyApproval::Person {
            return Ok(());
        }
        let path = self.approval_path(id)?;
        let approval = path
            .is_file()
            .then(|| read(&path, Some("apply-approval")))
            .transpose()?;
        let found = match &approval {
            None => "no approval is recorded",
            Some(approval) if approval["document_id"] != id => {
                "the recorded approval is of another document"
            }
            Some(approval) if approval["content"] != fingerprint => {
                "the document changed after it was approved"
            }
            Some(_) => return Ok(()),
        };
        Err(Rejection(json!({
            "code": "approval_required",
            "message": format!(
                "apply_approval of .arp/config.yml is person, and {found}: ask the user to run `{}` in their own terminal, and wait; the command asks them to confirm and does not run from an agent's shell",
                suggest("documents approve", &[id], "--approved-by <their name>")
            ),
            "document_id": id,
        }))
        .into())
    }

    /// Removes the approval of the document `id`, which the apply it allows
    /// uses up, with the `changes` of that apply: one that fails leaves the
    /// original as it was approved.
    pub(super) fn spend_approval(&self, changes: &mut Transaction, id: &str) -> Result<()> {
        let path = self.approval_path(id)?;
        if path.is_file() {
            changes.remove(&path, "use up the approval")?;
        }
        Ok(())
    }

    /// Removes the folder of the approvals once it holds none.
    pub(super) fn forget_spent_approvals(&self) -> Result<()> {
        crate::data::remove_empty_directories(&under(&self.arp, "approvals")?, &self.arp);
        Ok(())
    }
}
