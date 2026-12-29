//! Changes of several files and folders of a project made as one: all of them,
//! or none, also when the process ends in their midst.
//!
//! Replacing the folder of a document takes two moves, and applying an edit
//! writes the original and then its records. A process killed between two
//! such steps left neither the state before nor the one after. Each step is
//! therefore noted in a log, flushed to the disk, before it is made, and what
//! a step takes away is kept beside the log until the last is done. The log
//! being gone is what makes the changes: a log no process holds is of one
//! that ended before that, and whichever command comes next puts back what
//! was there ([`settle`]).
//!
//! The log is held by the operating system's lock on it, which a process
//! gives up however it ends, so a log being written is never taken for one
//! left behind.
//!
//! An edit made of several others makes each of them as one, and all of them
//! as one around that ([`Transaction::hold`]). A process killed there leaves
//! the logs of both, which are taken back the last begun first.
use super::{Stage, hash, hash_file, move_path, patiently, replace, under};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

/// The log in the folder of a transaction.
const LOG: &str = "transaction.log";
/// The note of a running command, in a folder of its own beside those of the
/// transactions, until the operation log has the command.
pub const OPERATION: &str = "operation.jsonl";
/// How long a command waits in all for the changes other processes are making.
const WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// The age from which a folder a killed process left in `.arp/work` is
/// removed: no command runs as long.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);
/// The most moves one line of the log holds.
const NOTED_TOGETHER: usize = 32;
/// The lock files whose time of change tells that documents or the registry
/// changed ([`changed`]).
const TRACES: [&str; 2] = ["rust-documents.lock", "registry.lock"];

/// The logs this process holds, which it must not wait for.
static OWN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn own() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    OWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long this process has waited for others, in milliseconds: a command
/// opens its project more than once, and reads again what a change came
/// within.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// Held while folders are put in place: what is taken back removes the empty
/// folders above it, which another thread may have just made for its own.
fn placing() -> MutexGuard<'static, ()> {
    static PLACING: Mutex<()> = Mutex::new(());
    PLACING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One step, by paths from the project root with `/` between names.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    /// Files or folders moved, in this order. `there` lists which of the
    /// paths [`mentioned`] in them existed before the first: together with
    /// what exists now it tells how many moves were made.
    Moved {
        moves: Vec<(String, String)>,
        there: Vec<String>,
    },
    /// A folder made.
    Made(String),
    /// A folder removed once it was empty.
    Emptied(String),
    /// A file written with the content whose hash is `after`, where `before`
    /// keeps the file there was.
    Wrote {
        path: String,
        before: Option<String>,
        after: String,
    },
    /// A folder that other changes replace from here on, and where it is kept
    /// as it was before them.
    Held { folder: String, before: String },
}

/// `path` with the folder `from` it is, or lies in, replaced by `to`.
fn moved(path: &str, from: &str, to: &str) -> Option<String> {
    let rest = path.strip_prefix(from)?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
}

/// The paths `moves` name, and those each of them was at before an earlier
/// move took it along.
fn mentioned(moves: &[(String, String)]) -> BTreeSet<String> {
    let mut paths: BTreeSet<String> = moves
        .iter()
        .flat_map(|(from, to)| [from.clone(), to.clone()])
        .collect();
    for (from, to) in moves.iter().rev() {
        let earlier: Vec<String> = paths.iter().filter_map(|p| moved(p, to, from)).collect();
        paths.extend(earlier);
    }
    paths
}

/// How many of `moves` were made, when `there` existed before the first and
/// `exists` tells what does now; `None` when no number of them gives that.
fn made(
    moves: &[(String, String)],
    there: &[String],
    exists: impl Fn(&str) -> Result<bool>,
) -> Result<Option<usize>> {
    let paths = mentioned(moves);
    let mut now = BTreeSet::new();
    for path in &paths {
        if exists(path)? {
            now.insert(path.clone());
        }
    }
    let mut then: BTreeSet<String> = there.iter().cloned().collect();
    for count in 0..=moves.len() {
        if then == now {
            return Ok(Some(count));
        }
        let Some((from, to)) = moves.get(count) else {
            break;
        };
        then = paths
            .iter()
            .filter(|path| match moved(path, to, from) {
                Some(earlier) => then.contains(&earlier),
                None => then.contains(*path) && moved(path, from, to).is_none(),
            })
            .cloned()
            .collect();
    }
    Ok(None)
}

/// The steps noted so far, in memory and in the file that holds them.
struct Log {
    file: fs::File,
    path: PathBuf,
    /// Its place among the logs of the process that began it, which is the
    /// first line of the file: changes are taken back before those begun
    /// around them.
    order: u64,
    /// Each step, with where its line begins in the file.
    steps: Vec<(Step, u64)>,
}

impl Log {
    /// A new log in `folder`, held by this process before it has its name.
    fn new(folder: &Path) -> Result<Self> {
        static BEGUN: AtomicU64 = AtomicU64::new(0);
        let path = folder.join(LOG);
        let making = folder.join("transaction.new");
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&making)?;
        file.try_lock().context("hold the log of the changes")?;
        let order = BEGUN.fetch_add(1, Ordering::Relaxed);
        file.write_all(format!("{order}\n").as_bytes())?;
        own().insert(path.clone());
        let log = Self {
            file,
            path,
            order,
            steps: vec![],
        };
        patiently(|| fs::rename(&making, &log.path))?;
        Ok(log)
    }

    /// The log a process that ended left at `path`, held by this one now;
    /// `Err(true)` while another process holds it, `Err(false)` when it is
    /// gone.
    fn left(path: &Path) -> Result<Result<Self, bool>> {
        let opened = fs::OpenOptions::new().read(true).write(true).open(path);
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Err(false)),
            // Windows denies access to a file being deleted.
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return Ok(Err(true));
            }
            Err(error) => return Err(error.into()),
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(Err(true)),
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        // Its holder may have ended between the two steps above.
        if !path.is_file() {
            return Ok(Err(false));
        }
        let mut text = vec![];
        file.read_to_end(&mut text)?;
        let no_log = || format!("{} is no log of ARP's", path.display());
        let (mut order, mut steps) = (0, vec![]);
        let mut at = 0;
        for line in text.split_inclusive(|byte| *byte == b'\n') {
            // A line not written to its end is of a step not begun.
            let Some(noted) = line.strip_suffix(b"\n") else {
                break;
            };
            if at == 0 {
                order = serde_json::from_slice(noted).with_context(no_log)?;
            } else {
                let step = serde_json::from_slice(noted).with_context(no_log)?;
                steps.push((step, at));
            }
            at += line.len() as u64;
        }
        own().insert(path.to_owned());
        Ok(Ok(Self {
            file,
            path: path.to_owned(),
            order,
            steps,
        }))
    }

    fn push(&mut self, step: Step) -> Result<()> {
        let mut line = serde_json::to_vec(&step)?;
        line.push(b'\n');
        let at = self.file.seek(SeekFrom::End(0))?;
        self.file.write_all(&line)?;
        self.file.sync_data()?;
        self.steps.push((step, at));
        Ok(())
    }

    /// Takes back every step below the project `root`, the last first,
    /// removing the folders left empty below `arp`. Returns the files changed
    /// by others since, which are left as they are.
    fn undo(&mut self, root: &Path, arp: &Path) -> Result<Vec<String>> {
        let mut left = vec![];
        let _placing = placing();
        while let Some((step, at)) = self.steps.last() {
            left.extend(step.undo(root, arp)?);
            self.file.set_len(*at)?;
            self.file.sync_data()?;
            self.steps.pop();
        }
        Ok(left)
    }

    /// Removes the log, which ends the changes, and tells readers of them.
    fn end(&self, arp: &Path) -> std::io::Result<()> {
        patiently(|| fs::remove_file(&self.path))?;
        touch(arp);
        Ok(())
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        own().remove(&self.path);
    }
}

impl Step {
    /// Puts back what the step changed, whether it was made whole, in part or
    /// not at all. Returns the file it wrote when another program has written
    /// it since: that one is kept.
    fn undo(&self, root: &Path, arp: &Path) -> Result<Option<String>> {
        let exists =
            |path: &str| -> Result<bool> { Ok(fs::symlink_metadata(under(root, path)?).is_ok()) };
        match self {
            Step::Moved { moves, there } => {
                let made = made(moves, there, exists)?.with_context(|| {
                    let paths: Vec<_> = moves.iter().map(|(from, _)| from.as_str()).collect();
                    format!("what is at {} is not as it was left", paths.join(", "))
                })?;
                for (from, to) in moves[..made].iter().rev() {
                    let (from, to) = (under(root, from)?, under(root, to)?);
                    if let Some(parent) = from.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    move_path(&to, &from, "put back")?;
                    if let Some(parent) = to.parent() {
                        super::remove_empty_directories(parent, arp);
                    }
                }
            }
            Step::Made(folder) => {
                let folder = under(root, folder)?;
                if let Err(error) = fs::remove_dir(&folder)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    // One another program has put a file in since stays.
                    ensure!(
                        folder.read_dir()?.next().is_some(),
                        "remove {}: {error}",
                        folder.display()
                    );
                }
            }
            Step::Emptied(folder) => fs::create_dir_all(under(root, folder)?)?,
            Step::Wrote {
                path,
                before,
                after,
            } => {
                let file = under(root, path)?;
                let kept = before.as_ref().map(|kept| under(root, kept)).transpose()?;
                let kept = kept.filter(|kept| kept.is_file());
                if !file.exists() {
                    // Not yet written, or deleted since by another program.
                    return Ok(None);
                }
                let now = hash_file(&file, false)?;
                if now != *after {
                    let as_before = match (&kept, before) {
                        (Some(kept), _) => hash_file(kept, false)? == now,
                        // Put back already.
                        (None, before) => before.is_some(),
                    };
                    return Ok((!as_before).then(|| path.clone()));
                }
                match kept {
                    Some(kept) => move_path(&kept, &file, "put back")?,
                    None if before.is_some() => {}
                    None => patiently(|| fs::remove_file(&file))?,
                }
            }
            Step::Held { folder, before } => {
                let (folder, kept) = (under(root, folder)?, under(root, before)?);
                // Put back already where nothing is kept.
                if kept.is_dir() {
                    if folder.exists() {
                        let gone = under(root, &format!("{before}-after"))?;
                        move_path(&folder, &gone, "take away")?;
                    }
                    if let Some(parent) = folder.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    move_path(&kept, &folder, "put back")?;
                }
            }
        }
        Ok(None)
    }
}

/// Tells the readers of the project of `arp` that its documents change.
fn touch(arp: &Path) {
    for name in TRACES {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(arp.join(name)) {
            let _ = file.set_modified(SystemTime::now());
        }
    }
}

/// When the documents and the registry of the project of `arp` last changed,
/// or began to: a reading during which this changes may have seen a document
/// while it was put in place.
pub fn changed(arp: &Path) -> [Option<SystemTime>; 2] {
    TRACES.map(|name| {
        fs::metadata(arp.join(name))
            .and_then(|file| file.modified())
            .ok()
    })
}

/// Changes being made as one. Made by [`Transaction::run`].
pub struct Transaction {
    stage: Option<Stage>,
    /// The project root, which every path changed lies below.
    root: PathBuf,
    arp: PathBuf,
    log: Option<Log>,
    folders: u32,
    /// Whether the changes stay once they are made.
    kept: bool,
}

impl Transaction {
    /// Makes the changes `change` makes with the transaction it is given in
    /// the project of the folder `arp` (`.arp`): when it fails, or the
    /// process ends before it is done, everything is as it was before.
    pub fn run<T>(arp: &Path, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let mut transaction = Self {
            stage: Some(Stage::new_in(&under(arp, "work")?, arp)?),
            root: arp.parent().context("no project folder")?.to_owned(),
            arp: arp.to_owned(),
            log: None,
            folders: 0,
            kept: true,
        };
        let done = change(&mut transaction).and_then(|done| {
            if !transaction.kept {
                transaction.undo()?;
            }
            if let Some(log) = &transaction.log {
                log.end(arp).context("end the changes")?;
            }
            transaction.log = None;
            Ok(done)
        });
        done.map_err(|error| match transaction.undo() {
            Ok(left) if left.is_empty() => error,
            Ok(left) => {
                let left = left.join(", ");
                super::told_first(
                    error,
                    &format!(
                        "{left} was changed by another program meanwhile and is left as it is"
                    ),
                )
            }
            Err(failed) => super::told_first(error, &format!("{failed:#}")),
        })
    }

    /// Has the changes taken back once all are made: they are made for what
    /// they return.
    pub fn take_back(&mut self) {
        self.kept = false;
    }

    /// A new folder below `.arp/work`, removed when the changes are done.
    pub fn folder(&mut self) -> Result<PathBuf> {
        let folder = self.place();
        fs::create_dir(&folder)?;
        Ok(folder)
    }

    /// A path below `.arp/work` nothing is at: what is moved there is removed
    /// when the changes are done.
    pub fn place(&mut self) -> PathBuf {
        self.folders += 1;
        let stage = self.stage.as_ref().expect("the changes are not done");
        stage.path().join(self.folders.to_string())
    }

    /// Keeps the folder `folder` as it is, to be put back unless these changes
    /// are made to their end: other transactions may replace it and its files
    /// meanwhile, each file by a new one and none written over in place.
    pub fn hold(&mut self, folder: &Path) -> Result<()> {
        let kept = self.folder()?;
        for (name, path) in super::files(folder)? {
            let to = under(&kept, &name)?;
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            // Another name of the file, where the disk allows one.
            if fs::hard_link(&path, &to).is_err() {
                fs::copy(&path, &to)?;
            }
        }
        self.note(Step::Held {
            folder: self.named(folder)?,
            before: self.named(&kept)?,
        })?;
        self.may_stop();
        Ok(())
    }

    /// Moves files and folders, each as the third says, in this order,
    /// making the folders of `.arp` they go into.
    pub fn moves(&mut self, moves: &[(PathBuf, PathBuf, &str)]) -> Result<()> {
        // Which of the moves noted together were made is found by comparing
        // each with the others.
        for moves in moves.chunks(NOTED_TOGETHER) {
            self.note_moves(moves)?;
            self.make(moves)?;
        }
        Ok(())
    }

    fn note_moves(&mut self, moves: &[(PathBuf, PathBuf, &str)]) -> Result<()> {
        let named = moves
            .iter()
            .map(|(from, to, _)| Ok((self.named(from)?, self.named(to)?)))
            .collect::<Result<Vec<_>>>()?;
        let mut there = vec![];
        for path in mentioned(&named) {
            if fs::symlink_metadata(self.root.join(&path)).is_ok() {
                there.push(path);
            }
        }
        self.note(Step::Moved {
            moves: named,
            there,
        })
    }

    /// [`Transaction::moves`] that end the changes, with nothing to follow
    /// that can fail: a single one, before which nothing changed, is whole by
    /// itself and is not noted.
    pub fn last_moves(&mut self, moves: &[(PathBuf, PathBuf, &str)]) -> Result<()> {
        if self.log.is_none() && moves.len() == 1 {
            return self.make(moves);
        }
        self.moves(moves)
    }

    fn make(&mut self, moves: &[(PathBuf, PathBuf, &str)]) -> Result<()> {
        let _placing = placing();
        for (from, to, what) in moves {
            self.may_stop();
            if let Some(parent) = to.parent()
                && let Err(error) = fs::create_dir_all(parent)
            {
                return Err(anyhow!(error).context(format!("make {}", parent.display())));
            }
            let moved = move_path(from, to, what);
            if moved.is_err()
                && self.log.is_none()
                && let Some(parent) = to.parent()
            {
                super::remove_empty_directories(parent, &self.arp);
            }
            moved?;
        }
        // One not noted was whole.
        if self.log.is_some() {
            self.may_stop();
        }
        Ok(())
    }

    /// Makes the folders missing above `path`.
    pub fn make_parents(&mut self, path: &Path) -> Result<()> {
        let mut missing = vec![];
        let mut parent = path.parent();
        while let Some(folder) = parent.filter(|folder| !folder.exists()) {
            missing.push(folder.to_owned());
            parent = folder.parent();
        }
        for folder in missing.into_iter().rev() {
            self.note(Step::Made(self.named(&folder)?))?;
            fs::create_dir(&folder)
                .with_context(|| format!("make the folder {}", folder.display()))?;
            self.may_stop();
        }
        Ok(())
    }

    /// Removes the empty folder `folder`.
    pub fn remove_empty(&mut self, folder: &Path) -> Result<()> {
        self.note(Step::Emptied(self.named(folder)?))?;
        fs::remove_dir(folder)
            .with_context(|| format!("remove the moved folder {}", folder.display()))?;
        self.may_stop();
        Ok(())
    }

    /// Writes `bytes` to the file at `path`, when it holds others.
    pub fn write(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        let mut before = None;
        if path.exists() {
            if fs::read(path)? == bytes {
                return Ok(());
            }
            // The file itself is kept, not a copy of it, where the disk
            // allows a second name: the new one takes its place.
            let kept = self.place();
            if fs::hard_link(path, &kept).is_err() {
                replace(&kept, &fs::read(path)?)?;
            }
            before = Some(self.named(&kept)?);
        }
        self.note(Step::Wrote {
            path: self.named(path)?,
            before,
            after: hash(bytes),
        })?;
        self.may_stop();
        replace(path, bytes)?;
        self.may_stop();
        Ok(())
    }

    /// Removes the file or folder at `path`: what it held is gone once the
    /// changes are done.
    pub fn remove(&mut self, path: &Path, what: &str) -> Result<()> {
        let gone = self.place();
        self.moves(&[(path.to_owned(), gone, what)])
    }

    /// `path` as the log names it.
    fn named(&self, path: &Path) -> Result<String> {
        let below = super::below(path, &self.root)?
            .with_context(|| format!("{} is not in the project", path.display()))?;
        let name = below.to_str().context("file name is not Unicode")?;
        Ok(name.replace('\\', "/"))
    }

    /// Notes `step`, about to be made.
    fn note(&mut self, step: Step) -> Result<()> {
        if self.log.is_none() {
            let stage = self.stage.as_ref().expect("the changes are not done");
            self.log = Some(Log::new(stage.path())?);
            touch(&self.arp);
        }
        self.log.as_mut().unwrap().push(step)
    }

    /// Puts back everything changed. What cannot be is kept, with the log,
    /// for the next command to try again.
    fn undo(&mut self) -> Result<Vec<String>> {
        #[cfg(test)]
        if stop::ended() {
            // Changes around those a test ended end there with them.
            self.log = None;
            self.stage.take().map(Stage::keep);
        }
        let Some(mut log) = self.log.take() else {
            return Ok(vec![]);
        };
        // Changes made within these that could not be taken back at once.
        if log
            .steps
            .iter()
            .any(|(step, _)| matches!(step, Step::Held { .. }))
        {
            settle(&self.arp)?;
        }
        let undone = log
            .undo(&self.root, &self.arp)
            .and_then(|left| Ok(log.end(&self.arp).map(|()| left)?));
        undone.map_err(|error| {
            let kept = self.stage.take().map(Stage::keep).unwrap_or_default();
            let kept = format!(
                "putting back what was changed failed, and the next command tries it again; what was there is kept in {}",
                kept.display()
            );
            anyhow!("{kept}: {}", super::reason(&error))
        })
    }

    /// Ends the transaction where a test has it end, as a process killed
    /// there leaves it.
    fn may_stop(&mut self) {
        #[cfg(test)]
        if stop::due() {
            self.log = None;
            self.stage.take().map(Stage::keep);
            // Nothing of the command goes on, not what it does on an error.
            std::panic::resume_unwind(Box::new(stop::STOPPED));
        }
    }
}

impl Drop for Transaction {
    /// Changes a panic interrupts are taken back too.
    fn drop(&mut self) {
        let _ = self.undo();
    }
}

/// Puts back what processes that ended before their changes were done left
/// changed in the project of `arp`, and waits for the changes another process
/// is making: a document is not read, or taken for one not there, while it is
/// put in place. A command that waited [`WAIT`] for them is refused, one that
/// only reads too: the document it finds may hold a part of an edit.
pub fn settle(arp: &Path) -> Result<()> {
    const PAUSE: Duration = Duration::from_millis(5);
    let work = arp.join("work");
    loop {
        let started = std::time::Instant::now();
        let (mut left, mut held) = (vec![], false);
        for folder in left_folders(&work) {
            let path = folder.join(LOG);
            if !path.exists() || own().contains(&path) {
                continue;
            }
            match Log::left(&path).with_context(|| {
                format!(
                    "a command that ended before it was done left {}, which cannot be read; put back what it had moved there, then delete that folder and run the command again",
                    folder.display()
                )
            })? {
                Ok(log) => left.push((folder, log)),
                Err(true) => held = true,
                Err(false) => {}
            }
        }
        left.sort_by_key(|(_, log)| std::cmp::Reverse(log.order));
        for (folder, mut log) in left {
            let root = arp.parent().context("no project folder")?;
            log.undo(root, arp).with_context(|| {
                format!(
                    "a command that ended before it was done left changes that cannot be put back; what it had moved is in {}: put it back where it was, then delete that folder and run the command again",
                    folder.display()
                )
            })?;
            log.end(arp)?;
            drop(log);
            let _ = fs::remove_dir_all(&folder);
            super::remove_empty_directories(&work, arp);
        }
        if !held {
            return Ok(());
        }
        ensure!(
            u128::from(WAITED.load(Ordering::Relaxed)) < WAIT.as_millis(),
            "another command is still changing the documents of this project; run this again after it finishes"
        );
        std::thread::sleep(PAUSE);
        WAITED.fetch_add(started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

/// Removes the folders that processes killed long ago left in `.arp/work`,
/// but those whose changes are still to be put back or whose command is still
/// to be recorded.
pub fn sweep(arp: &Path) {
    let work = arp.join("work");
    for folder in left_folders(&work) {
        let age = fs::metadata(&folder)
            .and_then(|folder| folder.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok());
        let needed = [LOG, OPERATION]
            .iter()
            .any(|name| folder.join(name).exists());
        if age.is_some_and(|age| age > ABANDONED) && !needed {
            let _ = fs::remove_dir_all(&folder);
            super::remove_empty_directories(&work, arp);
        }
    }
}

/// The folders ARP made for its own use in `work`.
pub fn left_folders(work: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(work) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_string_lossy().starts_with(".tmp")
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .map(|entry| entry.path())
        .collect()
}

/// Has the transactions of a test end as those of a killed process.
#[cfg(test)]
pub(crate) mod stop {
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    };

    pub(super) const STOPPED: &str = "stopped by the test";

    thread_local! {
        static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
        static ENDED: Cell<bool> = const { Cell::new(false) };
    }

    /// Whether the test ended a transaction, and those around it with it.
    pub(super) fn ended() -> bool {
        ENDED.get()
    }

    /// Whether the transaction ends here.
    pub(super) fn due() -> bool {
        LEFT.with(|left| match left.get() {
            Some(0) => {
                left.set(None);
                ENDED.set(true);
                true
            }
            Some(more) => {
                left.set(Some(more - 1));
                false
            }
            None => false,
        })
    }

    /// Runs `change` until it is done, ending it a step later each time;
    /// after each end `check` finds what is left. Returns how often it ended.
    pub(crate) fn at_each_step(
        mut change: impl FnMut() -> anyhow::Result<()>,
        mut check: impl FnMut(usize),
    ) -> usize {
        for step in 0..1000 {
            LEFT.with(|left| left.set(Some(step)));
            let done = catch_unwind(AssertUnwindSafe(&mut change));
            let ended = LEFT.with(|left| left.take()).is_none();
            ENDED.set(false);
            match done {
                Err(stopped) if stopped.is::<&str>() && ended => check(step),
                Err(panic) => resume_unwind(panic),
                // Import answers what panics below it as an error.
                Ok(Err(error)) if ended => {
                    assert!(format!("{error:#}").contains(STOPPED), "{error:#}");
                    check(step);
                }
                Ok(done) => {
                    assert!(!ended, "went on after it was stopped");
                    done.unwrap();
                    return step;
                }
            }
        }
        panic!("never done")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = super::super::canonicalize(temp.path()).unwrap();
        for (path, text) in [
            (".arp/documents/a/one.yml", "one"),
            (".arp/documents/a/two.yml", "two"),
            (".arp/changes/a/one.yml", "new"),
            (".arp/changes/a/plan.json", "plan"),
            ("docs/a.txt", "original"),
            ("docs/old/b.txt", "b"),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        (temp, root)
    }

    fn held(root: &Path) -> Vec<(String, String)> {
        super::super::files(root)
            .unwrap()
            .into_iter()
            .map(|(name, path)| (name, fs::read_to_string(path).unwrap()))
            .collect()
    }

    /// Changes of each kind, some of them of what an earlier one moved.
    fn change(root: &Path) -> Result<()> {
        let arp = root.join(".arp");
        Transaction::run(&arp, |changes| {
            let (document, proposal) = (arp.join("documents/a"), arp.join("changes/a"));
            let ready = changes.place();
            let moves = [
                (proposal, ready.clone(), "take the proposal"),
                (ready.join("plan.json"), changes.place(), "set aside"),
                (document.clone(), changes.place(), "set aside"),
                (ready, document.clone(), "put in place"),
            ];
            changes.moves(&moves)?;
            changes.write(&document.join("one.yml"), b"newer")?;
            changes.write(&document.join("made.yml"), b"made")?;
            changes.write(&root.join("docs/a.txt"), b"written")?;
            let there = root.join("docs/new/deep/b.txt");
            changes.make_parents(&there)?;
            changes.moves(&[(root.join("docs/old/b.txt"), there, "move")])?;
            changes.remove_empty(&root.join("docs/old"))
        })
    }

    /// Wherever the process ends, the next command finds what was there
    /// before, and the changes can be made then.
    #[test]
    fn changes_ended_at_any_step_are_put_back_by_the_next_command() {
        let (_temp, root) = project();
        let arp = root.join(".arp");
        let before = held(&root);
        let ends = stop::at_each_step(
            || change(&root),
            |step| {
                settle(&arp).unwrap();
                assert_eq!(held(&root), before, "ended at step {step}");
                assert!(root.join("docs/old").is_dir() && !root.join("docs/new").exists());
                assert!(!arp.join("work").exists());
            },
        );
        assert!(ends > 10, "{ends}");
        let after = held(&root);
        let text = |path: &str| {
            after
                .iter()
                .find(|(name, _)| name == path)
                .unwrap()
                .1
                .clone()
        };
        assert_eq!(after.len(), 4, "{after:?}");
        assert_eq!(text(".arp/documents/a/one.yml"), "newer");
        assert_eq!(text("docs/a.txt"), "written");
        assert_eq!(text("docs/new/deep/b.txt"), "b");
        assert!(!arp.join("work").exists());
    }

    /// Changes made as one of several others: ended at any step, all of them
    /// are taken back, and those only tried leave nothing.
    #[test]
    fn changes_made_within_others_are_taken_back_with_them() {
        let (_temp, root) = project();
        let arp = root.join(".arp");
        let document = arp.join("documents/a");
        let within = |changes: &mut Transaction| -> Result<()> {
            changes.hold(&document)?;
            for text in ["first", "second"] {
                Transaction::run(&arp, |changes| {
                    let ready = changes.folder()?;
                    fs::write(ready.join("one.yml"), text)?;
                    let gone = changes.place();
                    changes.moves(&[
                        (document.clone(), gone, "set aside"),
                        (ready, document.clone(), "put in place"),
                    ])
                })?;
            }
            assert_eq!(fs::read(document.join("one.yml"))?, b"second");
            Ok(())
        };
        let before = held(&root);
        let tried = |changes: &mut Transaction| {
            changes.take_back();
            within(changes)
        };
        Transaction::run(&arp, tried).unwrap();
        assert_eq!(held(&root), before);
        let ends = stop::at_each_step(
            || Transaction::run(&arp, within),
            |step| {
                settle(&arp).unwrap();
                assert_eq!(held(&root), before, "ended at step {step}");
                assert!(!arp.join("work").exists());
            },
        );
        assert!(ends > 6, "{ends}");
        assert_eq!(held(&root).len(), before.len() - 1);
        assert_eq!(fs::read(document.join("one.yml")).unwrap(), b"second");
    }

    /// Changes that fail are taken back at once, and a file another program
    /// wrote meanwhile is kept and named.
    #[test]
    fn changes_that_fail_are_taken_back_but_not_what_others_wrote() {
        let (_temp, root) = project();
        let before = held(&root);
        let original = root.join("docs/a.txt");
        for others in [false, true] {
            let error = Transaction::run(&root.join(".arp"), |changes| -> Result<()> {
                changes.remove(&root.join(".arp/documents/a"), "remove")?;
                changes.write(&original, b"written")?;
                if others {
                    fs::write(&original, "by another")?;
                }
                Err(super::super::Rejection(json!({"code":"c","message":"not done"})).into())
            });
            // A refusal tells its message alone.
            let error = super::super::reason(&error.unwrap_err());
            assert!(error.contains("not done"), "{error}");
            assert_eq!(error.contains("docs/a.txt was changed"), others, "{error}");
            if others {
                assert_eq!(fs::read(&original).unwrap(), b"by another");
                fs::write(&original, "original").unwrap();
            }
            assert_eq!(held(&root), before);
        }
    }

    /// The changes a process is making are waited for, never taken back.
    #[test]
    fn changes_being_made_are_waited_for() {
        let (_temp, root) = project();
        let arp = root.join(".arp");
        let gone = arp.join("documents/a");
        fs::write(arp.join(TRACES[0]), "").unwrap();
        let untouched = changed(&arp);
        Transaction::run(&arp, |changes| {
            changes.remove(&gone, "remove")?;
            assert_ne!(changed(&arp), untouched);
            // Those of this process are its own.
            settle(&arp)?;
            // As another process finds them.
            let of_this = |log: &&PathBuf| log.starts_with(&arp);
            let log = own().iter().find(of_this).cloned().unwrap();
            own().remove(&log);
            // They take longer than it waits: it reads no half of them.
            let refused = settle(&arp).unwrap_err();
            assert!(
                refused.to_string().contains("after it finishes"),
                "{refused}"
            );
            // The same command does not wait again.
            let started = std::time::Instant::now();
            settle(&arp).unwrap_err();
            assert!(started.elapsed() < WAIT / 2);
            assert!(!gone.exists());
            own().insert(log);
            Ok(())
        })
        .unwrap();
        assert!(!gone.exists());
    }

    /// What was moved about by hand after the process ended is not guessed.
    #[test]
    fn changes_that_cannot_be_put_back_are_told_until_their_folder_is_deleted() {
        let (_temp, root) = project();
        let arp = root.join(".arp");
        stop::at_each_step(
            || {
                Transaction::run(&arp, |changes| {
                    changes.remove(&arp.join("documents/a"), "remove")
                })
            },
            |step| {
                if step == 1 {
                    fs::create_dir_all(arp.join("documents/a")).unwrap();
                    for _ in 0..2 {
                        let error = format!("{:#}", settle(&arp).unwrap_err());
                        assert!(error.contains("delete that folder"), "{error}");
                    }
                    let folder = left_folders(&arp.join("work")).remove(0);
                    fs::remove_dir_all(folder).unwrap();
                }
                settle(&arp).unwrap();
            },
        );
    }
}
