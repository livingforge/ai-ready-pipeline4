//! Several edits of one document made as one: the steps of a plan, the edits
//! of a script, the operations a move or a table is made of.
//!
//! Inspecting a document reads all of it, and so does the scratch copy each
//! edit has every pending change written to. Edits made as one hand the
//! inspection of what one left to the next, and the steps of a plan are tried
//! together after the last.
use super::*;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The edits of a [`Store`] being made as one, if any.
#[derive(Default)]
pub(super) struct AsOne(Mutex<Option<Run>>);

struct Run {
    /// The folder of the document edited.
    dir: PathBuf,
    /// The document as an edit left it, inspected before it was written.
    left: Option<Box<Inspection>>,
    /// Whether the edits leave their trial writes to one after the last.
    together: bool,
    /// Whether an edit has left its trial write so.
    untried: bool,
    /// Whether a trial write failed that an edit made none the less: an edit
    /// before it, not tried itself, may be why.
    failed: bool,
}

/// The scratch copy of an original every pending change was written to.
pub(super) struct Trial {
    pub(super) writeback: export::Writeback,
    /// What the writer tells of the changes.
    pub(super) told: Value,
    pub(super) preview: PathBuf,
    _stage: Stage,
}

/// Ends the run it is made for, however the edits end.
struct Ending<'a>(&'a AsOne);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        *self.0.run() = None;
    }
}

impl AsOne {
    fn run(&self) -> MutexGuard<'_, Option<Run>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(&self, of: impl FnOnce(&mut Run) -> T) -> Option<T> {
        self.run().as_mut().map(of)
    }
}

impl Store {
    /// Makes `edits`, several edits of the adopted document `id` or of its
    /// proposal, as one: where one of them fails, or the process ends before
    /// the last, the document is as it was before the first. With `dry_run`
    /// it is so in any case.
    pub fn edits_as_one<T>(
        &self,
        id: &str,
        proposal: bool,
        dry_run: bool,
        edits: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        self.made_as_one(id, proposal, dry_run, false, edits)
    }

    /// [`Store::edits_as_one`] for `steps` that make the same edits each time
    /// they are called: one trial write after the last tries all of them.
    /// Where an edit or that write is refused, the steps are made again with
    /// a trial write of each edit, which refuses the one that cannot be
    /// written. `steps` calls what it is given after each step and after the
    /// last: where each edit could be written and all together could not, it
    /// tries every pending change there, to refuse the step that makes them so.
    /// It does so the first time where the steps cannot be made `again`.
    pub fn steps_as_one<T>(
        &self,
        id: &str,
        proposal: bool,
        dry_run: bool,
        again: bool,
        steps: impl Fn(&dyn Fn() -> Result<()>) -> Result<T>,
    ) -> Result<T> {
        let dir = self.structure_dir(id, proposal)?;
        let each = |whole: bool| {
            self.made_as_one(id, proposal, dry_run, false, |_| {
                steps(&|| if whole { self.try_edits(&dir) } else { Ok(()) })
            })
        };
        if !again {
            return each(true);
        }
        let mut untried = false;
        let mut refused = false;
        let made = self.made_as_one(id, proposal, dry_run, true, |_| {
            let made = steps(&|| Ok(()));
            let ran = |run: &mut Run| (run.untried, run.failed);
            let (left, failed) = self.as_one.with(ran).unwrap_or_default();
            untried = left;
            let made = made?;
            ensure!(!failed, "a trial write of several edits failed");
            if untried {
                refused = true;
                self.try_edits(&dir)?;
            }
            Ok(made)
        });
        if made.is_ok() || !untried {
            return made;
        }
        each(refused)
    }

    fn made_as_one<T>(
        &self,
        id: &str,
        proposal: bool,
        dry_run: bool,
        together: bool,
        edits: impl FnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        let dir = self.structure_dir(id, proposal)?;
        let make = || {
            Transaction::run(&self.arp, |changes| {
                changes.hold(&dir)?;
                if dry_run {
                    changes.take_back();
                }
                edits(changes)
            })
        };
        // Edits made as one of others being so.
        if self.edits_joined() {
            return make();
        }
        *self.as_one.run() = Some(Run {
            dir: dir.clone(),
            left: None,
            together,
            untried: false,
            failed: false,
        });
        let ending = Ending(&self.as_one);
        let made = make()?;
        let left = self.as_one.with(|run| run.left.take()).flatten();
        drop(ending);
        // The status is told of the document as the last edit left it.
        if let Some(left) = left
            && !dry_run
            && matches!(self.fingerprint(&dir), Ok(Some(now)) if now == left.fingerprint)
        {
            self.written(id, &dir, *left);
        }
        Ok(made)
    }

    /// Whether edits are being made as one: what is told of the document
    /// after an edit is told once, after the last of them.
    pub fn edits_joined(&self) -> bool {
        self.as_one.run().is_some()
    }

    /// The document in `dir` as `inspected` found it, given up by an edit
    /// that read or wrote it: one after it made as one with it takes it from
    /// here.
    pub(super) fn leave(&self, dir: &Path, inspected: Inspection) {
        self.as_one.with(|run| {
            if run.dir == dir {
                run.left = Some(Box::new(inspected));
            }
        });
    }

    /// What an edit left of the document in `dir`, if its files are those of
    /// that inspection still.
    pub(super) fn left(&self, dir: &Path) -> Result<Option<Inspection>> {
        let left = |run: &mut Run| run.left.take_if(|_| run.dir == dir);
        let Some(left) = self.as_one.with(left).flatten() else {
            return Ok(None);
        };
        let now = self.fingerprint(dir)?;
        Ok((now.as_ref() == Some(&left.fingerprint)).then_some(*left))
    }

    /// Notes that an edit wrote the document `id` in `dir` as `checked` found
    /// it beforehand: the status told next is made from that inspection
    /// rather than by inspecting the document again.
    pub(super) fn written(&self, id: &str, dir: &Path, checked: Inspection) {
        if self.edits_joined() {
            self.leave(dir, checked);
            return;
        }
        let row = self.state_of(id, dir, Ok(checked));
        self.remember_state(id, dir, &row);
    }

    /// Whether the trial write of an edit is left to the one after the last
    /// of the edits made as one with it.
    pub(super) fn tried_later(&self) -> bool {
        let later = |run: &mut Run| {
            run.untried |= run.together;
            run.together
        };
        self.as_one.with(later).unwrap_or(false)
    }

    /// Writes every pending change of the document in `dir`, `checked` with
    /// the files `planned`, to a scratch copy of its original `book`, the
    /// sheets by their new names where they are `renamed`.
    pub(super) fn try_writing(
        &self,
        dir: &Path,
        checked: &Inspection,
        planned: &Planned,
        book: &Source,
        renamed: bool,
    ) -> Result<Trial> {
        let tried = (|| {
            let writeback = self.writeback(dir, checked, planned, book)?;
            let stage = Stage::new_in(&under(&self.arp, "cache/export")?, &self.arp)?;
            let source = under(&self.root, string(&checked.meta["source"]["path"])?)?;
            let preview = stage
                .path()
                .join(source.file_name().context("missing filename")?);
            let edits = if renamed {
                writeback.edits(checked)?
            } else {
                writeback.trial_edits(checked)?
            };
            let told = book.patch(&preview, &edits)?;
            Ok(Trial {
                writeback,
                told,
                preview,
                _stage: stage,
            })
        })();
        tried.map_err(|error: anyhow::Error| {
            self.write_failed();
            sheet_edit::rejection("writeback_refused", format!("{error:#}"))
        })
    }

    /// Notes that every pending change could not be written: the reason may
    /// be an edit not tried yet.
    pub(super) fn write_failed(&self) {
        self.as_one.with(|run| run.failed |= run.untried);
    }

    /// Writes the document in `dir` with every pending change to a scratch
    /// copy, as export will.
    fn try_edits(&self, dir: &Path) -> Result<()> {
        let inspected = self.inspect(dir, false)?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        self.try_writing(dir, &inspected, &Planned::new(), &book, true)?;
        self.leave(dir, inspected);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;
    use std::cell::Cell;

    fn format(range: &str, merge: bool) -> FormatRequest {
        FormatRequest {
            sheet: "S".into(),
            range: range.into(),
            from: None,
            wrap: None,
            shrink: None,
            horizontal: None,
            vertical: None,
            bold: (!merge).then_some(true),
            italic: None,
            strike: None,
            underline: None,
            fill: None,
            number_format: None,
            borders: vec![],
            row_height: None,
            column_width: None,
            merge: merge.then_some(true),
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        }
    }

    /// The steps of a plan are inspected each from what the one before left
    /// and tried once, after the last.
    #[test]
    fn steps_are_tried_once_and_take_over_what_the_last_one_left() {
        let project = Project::orders();
        let store = &project.store;
        let dir = store.structure_dir(BOOK, false).unwrap();
        let rename = |sheet: &str, name: &str| {
            let edit = SheetChangeEdit {
                sheet: sheet.into(),
                name: Some(name.into()),
                id: None,
                reason: "test".into(),
                base: None,
                dry_run: false,
            };
            store.change_worksheet(BOOK, false, &edit)
        };
        let made = Cell::new(0);
        store
            .steps_as_one(BOOK, false, false, true, |_| {
                made.set(made.get() + 1);
                let step = |tried: bool| {
                    let run = store.as_one.with(|run| {
                        let left = run.left.as_ref().map(|left| left.fingerprint.clone());
                        (run.untried, left)
                    });
                    let now = store.fingerprint(&dir).unwrap();
                    assert_eq!(run, Some((!tried, now)));
                };
                rename("S", "U")?;
                step(false);
                store.format_cells(BOOK, false, &format("A1", false))?;
                step(false);
                project.insert_rows("rows", Position::After("r2".into()), 1)?;
                step(false);
                rename("T", "V")
            })
            .unwrap();
        assert_eq!(made.get(), 1);
        assert!(!store.edits_joined());
        assert_eq!(project.operation_ids().len(), 4);
        // A script may catch the refusal of an edit, so its edits are tried
        // each when it is made.
        store
            .edits_as_one(BOOK, false, false, |_| {
                assert!(
                    store
                        .format_cells(BOOK, false, &format("A2:B2", true))
                        .is_err()
                );
                store.format_cells(BOOK, false, &format("B2", false))
            })
            .unwrap();
        assert_eq!(project.operation_ids().len(), 5);
    }

    /// A step that cannot be written is refused itself, though the steps
    /// after it could be made, and leaves the document as it was.
    #[test]
    fn a_step_that_cannot_be_written_is_the_one_refused() {
        let project = Project::orders();
        let store = &project.store;
        let before = project.files();
        for swallowed in [false, true] {
            let last = Cell::new(0);
            let steps = |_: &dyn Fn() -> Result<()>| {
                last.set(1);
                store.format_cells(BOOK, false, &format("A1", false))?;
                last.set(2);
                store.format_cells(BOOK, false, &format("A2:B2", true))?;
                last.set(3);
                if swallowed {
                    // A failure an edit goes on after, as rows inserted whose
                    // numbers could not be written.
                    store.shown_sheets(BOOK, false).ok();
                }
                store.format_cells(BOOK, false, &format("A3", false))
            };
            let error = store
                .steps_as_one(BOOK, false, false, true, steps)
                .unwrap_err();
            assert_eq!(code(Err(error)), "writeback_refused");
            assert_eq!(last.get(), 2);
            assert_eq!(project.files(), before);
        }
    }

    /// Where each step can be written and all together cannot, the step after
    /// which they cannot is refused, not the last.
    #[test]
    fn the_step_that_leaves_what_cannot_be_written_is_refused() {
        let project = Project::orders();
        let store = &project.store;
        let original = project.original(BOOK);
        let bytes = fs::read(&original).unwrap();
        let before = project.files();
        let last = Cell::new(0);
        let steps = |tried: &dyn Fn() -> Result<()>| {
            fs::write(&original, &bytes)?;
            last.set(1);
            store.format_cells(BOOK, false, &format("A1", false))?;
            tried()?;
            last.set(2);
            // No edit tells that the original takes none any more.
            store.format_cells(BOOK, false, &format("A2", false))?;
            fs::write(&original, "no workbook")?;
            tried()?;
            last.set(3);
            tried()
        };
        store
            .steps_as_one(BOOK, false, false, true, steps)
            .unwrap_err();
        assert_eq!(last.get(), 2);
        assert_eq!(project.files(), before);
    }
}
