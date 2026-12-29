//! The structure view `documents structure-read` writes without --out: one
//! place for each document ID, whichever of its adopted document and its
//! proposal the view is of, which the view itself tells.
use super::*;

/// Whether a structure view is of the adopted document and of the proposal,
/// as they are now.
struct Of {
    adopted: bool,
    proposal: bool,
}

/// The option that names the proposal or the adopted document.
fn which(proposal: bool) -> &'static str {
    if proposal { "--proposal" } else { "--adopted" }
}

pub(super) fn no_structure(id: &str) -> anyhow::Error {
    anyhow::anyhow!("{id} has no structure interpretation: text documents have none")
}

impl Store {
    /// Where the structure view of `id` is without --out, from the project
    /// root.
    pub fn structure_view_place(id: &str) -> String {
        format!(".arp/work/structure/{id}.yml")
    }

    /// Where the outdated view of `id` a new one took the place of is kept,
    /// with corrections it may hold, until a view of it is saved.
    fn outdated_view_place(id: &str) -> String {
        format!(".arp/work/structure/{id}.outdated.yml")
    }

    /// Whether the project holds both an adopted document and a proposal `id`.
    pub fn holds_both(&self, id: &str) -> bool {
        self.held(id) == (true, true)
    }

    fn held(&self, id: &str) -> (bool, bool) {
        (self.holds("documents", id), self.holds("changes", id))
    }

    /// Which of the two, while they hold the version it was taken of, `view`
    /// is a structure view of.
    fn structure_view_of(&self, id: &str, view: &Value) -> Result<Of> {
        let of = |proposal: bool, held: bool| -> Result<bool> {
            if !held {
                return Ok(false);
            }
            let meta = read(
                &self.structure_dir(id, proposal)?.join("document.yml"),
                None,
            )?;
            Ok(view["extraction_hash"] == meta["extraction"]
                && view["source"]["sha256"] == meta["source"]["sha256"])
        };
        let (adopted, proposal) = self.held(id);
        Ok(Of {
            adopted: of(false, adopted)?,
            proposal: of(true, proposal)?,
        })
    }

    /// Refuses an `id` of no document, and one whose format has no structure
    /// interpretation.
    fn ensure_structured(&self, id: &str, proposal: bool, adopted: bool) -> Result<()> {
        let proposal = proposal || !adopted && self.held(id) == (false, true);
        let folder = self.structure_dir(id, proposal)?;
        let meta = folder.join("document.yml");
        if !meta.is_file() {
            return Err(self.not_found(&folder));
        }
        let meta = read(&meta, None)?;
        if inspection::structure_format(&meta)? {
            Ok(())
        } else {
            Err(no_structure(id))
        }
    }

    /// The structure view of `id` a command given no other works on. Without
    /// one, the command that takes it is told, where one can be taken.
    pub fn structure_view(&self, id: &str, proposal: bool, adopted: bool) -> Result<PathBuf> {
        self.ensure_structured(id, proposal, adopted)?;
        let place = Self::structure_view_place(id);
        let view = under(&self.root, &place)?;
        if view.is_file() {
            return Ok(view);
        }
        let take = |which: &str| suggest("documents structure-read", &[id], which);
        let takes: Vec<String> = if proposal || adopted {
            vec![take(which(proposal))]
        } else if self.held(id) == (true, true) {
            [true, false].map(|proposal| take(which(proposal))).into()
        } else {
            vec![take("")]
        };
        Err(Rejection(json!({"code":"structure_view_missing",
            "message":format!("no structure view of {id} is at {place}: take one first with `{}`, or name another by its path", takes.join("` or `")),
            "next_actions":takes}))
        .into())
    }

    /// Whether a command on the structure view at `view` is one on the
    /// proposal of `id`: as the command line says ([`Store::names_proposal`]),
    /// or else whichever the view was taken of. None when it was taken of
    /// what both hold.
    pub fn structure_proposal(
        &self,
        id: &str,
        proposal: bool,
        adopted: bool,
        view: &Path,
    ) -> Result<Option<bool>> {
        if !proposal && !adopted && self.held(id) == (true, true) {
            let of = self.structure_view_of(id, &read(view, None)?)?;
            if of.adopted && of.proposal {
                return Ok(None);
            }
            if of.adopted || of.proposal {
                return Ok(Some(of.proposal));
            }
        }
        self.names_proposal(id, proposal, adopted).map(Some)
    }

    /// Makes room at `path`, the place of the structure view of `id`, for a
    /// new one of the proposal or the adopted document as `proposal` says. A
    /// view of an earlier version, which can no longer be saved, and a file
    /// that cannot be read as one are put aside: returns where, from the
    /// project root. For one that still can be saved, the command is refused.
    pub fn clear_structure_view(
        &self,
        id: &str,
        proposal: bool,
        path: &Path,
    ) -> Result<Option<String>> {
        if !path.exists() {
            return Ok(None);
        }
        let place = Self::structure_view_place(id);
        let of = match read(path, None) {
            Ok(view) => self.structure_view_of(id, &view)?,
            Err(_) => Of {
                adopted: false,
                proposal: false,
            },
        };
        let (same, other) = if proposal {
            (of.proposal, of.adopted)
        } else {
            (of.adopted, of.proposal)
        };
        if same {
            let go_on = suggest("spec structure read", &[id], "");
            return Err(Rejection(json!({"code":"structure_view_exists",
                "message":format!("a structure view of {id} as it is now is already at {place}: go on with it, as with `{go_on}`, or to give up what was corrected in it, delete that file and take a new one"),
                "next_actions":[go_on]}))
            .into());
        }
        if other {
            let held = if proposal {
                "adopted document"
            } else {
                "proposal"
            };
            let save = suggest("documents structure-save", &[id], which(!proposal));
            return Err(Rejection(json!({"code":"structure_view_exists",
                "message":format!("the structure view at {place} is of the {held} of {id}: save it first with `{save}` once it is checked, or to give up what was corrected in it, delete that file")}))
            .into());
        }
        let aside = Self::outdated_view_place(id);
        crate::data::move_path(
            path,
            &under(&self.root, &aside)?,
            "put the outdated structure view aside",
        )?;
        Ok(Some(aside))
    }

    /// Removes the structure view a discarded proposal of `id` leaves, unless
    /// it is one of the adopted document.
    pub(super) fn drop_outdated_structure_view(&self, id: &str) -> Result<()> {
        let path = under(&self.root, &Self::structure_view_place(id))?;
        if !path.is_file() {
            return Ok(());
        }
        // One that cannot be read is left for whoever wrote it.
        let Ok(view) = read(&path, None) else {
            return Ok(());
        };
        let of = self.structure_view_of(id, &view)?;
        if of.adopted || of.proposal {
            return Ok(());
        }
        self.remove_structure_view(id)
    }

    /// Removes the structure view of `id` and the outdated one before it, with
    /// the folders they leave empty.
    pub fn remove_structure_view(&self, id: &str) -> Result<()> {
        for place in [
            Self::structure_view_place(id),
            Self::outdated_view_place(id),
        ] {
            let path = under(&self.root, &place)?;
            match fs::remove_file(&path) {
                Ok(()) => remove_empty_directories(path.parent().unwrap(), &self.arp),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("remove the structure view {}", path.display()));
                }
            }
        }
        Ok(())
    }

    /// Makes the structure view of the document moved from `from` that of
    /// `to`, with its original at the project path `source`.
    pub(super) fn move_structure_view(&self, from: &str, to: &str, source: &str) -> Result<()> {
        let place = |place: String| under(&self.root, &place);
        let path = place(Self::structure_view_place(from))?;
        let outdated = place(Self::outdated_view_place(from))?;
        let moved = place(Self::structure_view_place(to))?;
        if path.is_file() || outdated.is_file() {
            fs::create_dir_all(moved.parent().unwrap())?;
        }
        if outdated.is_file() {
            crate::data::move_path(
                &outdated,
                &place(Self::outdated_view_place(to))?,
                "move the outdated structure view",
            )?;
        }
        // One that cannot be read is left for whoever wrote it.
        if path.is_file()
            && let Ok(mut view) = read(&path, None)
        {
            crate::document_structure::relocate(&mut view, to, source);
            write(&moved, &view)?;
            return self.remove_structure_view(from);
        }
        Ok(())
    }
}
