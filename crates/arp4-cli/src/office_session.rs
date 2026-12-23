//! Desktop Office kept open over the originals of one command. Starting an
//! application takes longer than what most originals need of it, so a
//! disposable worker process starts it once and is given one original after
//! another: requests on its standard input, replies on its standard output, a
//! JSON object a line. Closing its input ends the application and the worker.
//!
//! The application runs on a desktop of its own, so that no document the user
//! opens meanwhile is in it when it is ended. A window it shows there cannot be
//! answered: an original that has one stand is given up.

use crate::office_conversion::{Saved, Stage};
use crate::rights_management::Application;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Seek, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    time::{Duration, Instant},
};

/// Seconds Office may take for one original. A prompt or a sign-in it cannot
/// show ends here.
pub(crate) const TIMEOUT: u64 = 180;
/// How long the application may take to start. Ended while it starts, the
/// worker would leave it running, so this is longer than any start takes.
const START: Duration = Duration::from_secs(TIMEOUT + 30);
/// How long the application may take to quit; what it saved is read by then.
const QUIT: Duration = Duration::from_secs(30);
/// How long a window may stand on the application's desktop: longer than those
/// that tell of progress, or sign in by themselves.
#[cfg_attr(not(windows), allow(dead_code))]
const STANDING: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Request {
    /// Save `source` to `output` without its rights management protection.
    Unprotect { source: String, output: String },
    /// Save `source`, of the binary format `format`, as Open XML to `output`,
    /// whose extension the worker adds.
    Convert {
        format: String,
        source: String,
        output: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reply {
    /// The application started. Sent once, before any request is read.
    Ready,
    /// What was removed.
    Unprotected(Vec<String>),
    Converted(Saved),
    Failed {
        stage: Stage,
        message: String,
    },
    /// The application showed a window of this title, which stayed. It is still
    /// at the request; ending the worker ends it.
    Blocked(String),
    /// The application is not to be used any more. The request was not begun,
    /// and the worker ends.
    Gone,
}

/// Why a request has no reply.
#[derive(Debug)]
pub(crate) enum Trouble {
    TimedOut,
    /// It showed a window of this title, which nobody can answer.
    Blocked(String),
    /// The application did not start or its worker ended.
    Down(String),
}

struct Worker {
    application: Application,
    requests: Option<Box<dyn Write>>,
    replies: Receiver<Reply>,
    process: Option<Child>,
    log: Option<fs::File>,
}

impl Worker {
    /// Starts this executable as the worker of `application`.
    fn spawn(application: Application) -> anyhow::Result<Self> {
        let log = tempfile::tempfile()?;
        let mut command = Command::new(crate::office_worker::executable()?);
        command
            .arg("--internal-office-session")
            .arg(application.name())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log.try_clone()?));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut process = command.spawn()?;
        let requests = process.stdin.take().expect("piped");
        let output = process.stdout.take().expect("piped");
        let (sender, replies) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Some(reply) = line.ok().and_then(|line| serde_json::from_str(&line).ok())
                else {
                    break;
                };
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            application,
            requests: Some(Box::new(requests)),
            replies,
            process: Some(process),
            log: Some(log),
        })
    }

    fn reply(&mut self, within: Duration) -> Result<Reply, Trouble> {
        self.replies.recv_timeout(within).map_err(|error| {
            // Its job ends the application with the worker.
            self.kill();
            match error {
                RecvTimeoutError::Timeout => Trouble::TimedOut,
                RecvTimeoutError::Disconnected => Trouble::Down(self.logged()),
            }
        })
    }

    /// The reply to `request`; [`Reply::Gone`] also when the worker ended
    /// before it could be given the request.
    fn ask(&mut self, request: &Request, within: Duration) -> Result<Reply, Trouble> {
        let mut line = serde_json::to_vec(request).expect("a request is JSON");
        line.push(b'\n');
        let requests = self.requests.as_mut().expect("open until dropped");
        if requests
            .write_all(&line)
            .and_then(|()| requests.flush())
            .is_err()
        {
            return Ok(Reply::Gone);
        }
        match self.reply(within)? {
            Reply::Blocked(title) => {
                self.kill();
                Err(Trouble::Blocked(title))
            }
            reply => Ok(reply),
        }
    }

    fn kill(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    /// What the ended worker wrote to its standard error.
    fn logged(&mut self) -> String {
        let mut text = vec![];
        if let Some(log) = &mut self.log
            && log.rewind().is_ok()
        {
            let _ = log.read_to_end(&mut text);
        }
        match String::from_utf8_lossy(&text).trim() {
            "" => "the process driving it ended".to_owned(),
            text => text.to_owned(),
        }
    }
}

impl Drop for Worker {
    /// Lets the application quit, and returns once it has.
    fn drop(&mut self) {
        self.requests = None;
        let started = Instant::now();
        while let Some(process) = &mut self.process {
            match process.try_wait() {
                Ok(None) if started.elapsed() < QUIT => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(Some(_)) => self.process = None,
                _ => self.kill(),
            }
        }
    }
}

/// The windows shown while the application is at an original, and since when.
#[derive(Default)]
#[cfg_attr(not(windows), allow(dead_code))]
struct Shown(Vec<(isize, Instant)>);

#[cfg_attr(not(windows), allow(dead_code))]
impl Shown {
    /// Notes the `visible` windows, and returns the one that has stayed for
    /// [`STANDING`], if any.
    fn standing(&mut self, visible: &[isize], now: Instant) -> Option<isize> {
        self.0.retain(|(window, _)| visible.contains(window));
        for window in visible {
            if !self.0.iter().any(|(known, _)| known == window) {
                self.0.push((*window, now));
            }
        }
        self.0
            .iter()
            .find(|(_, since)| now.duration_since(*since) >= STANDING)
            .map(|(window, _)| *window)
    }
}

type Start = Box<dyn FnMut(Application) -> anyhow::Result<Worker>>;

/// Desktop Office for the originals of one command. An application starts
/// with the first original it is asked for and stays open for the next ones.
/// One is open at a time: asking for another quits it, so originals are given
/// in the order of their applications. Dropped, it quits.
pub struct Office {
    start: Start,
    worker: Option<Worker>,
    launched: usize,
    timeout: Duration,
}

impl Default for Office {
    fn default() -> Self {
        Self {
            start: Box::new(Worker::spawn),
            worker: None,
            launched: 0,
            timeout: Duration::from_secs(TIMEOUT),
        }
    }
}

impl Office {
    /// How many times an application was started.
    pub fn launched(&self) -> usize {
        self.launched
    }

    /// The reply of `application` to `request`. After trouble the application
    /// is started again for the next original.
    pub(crate) fn ask(
        &mut self,
        application: Application,
        request: &Request,
    ) -> Result<Reply, Trouble> {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.application != application)
        {
            self.worker = None;
        }
        if let Some(worker) = &mut self.worker {
            match worker.ask(request, self.timeout) {
                // Not this original's doing: it is given to a new one.
                Ok(Reply::Gone) => self.worker = None,
                Ok(reply) => return Ok(reply),
                Err(trouble) => {
                    self.worker = None;
                    return Err(trouble);
                }
            }
        }
        self.launched += 1;
        let mut worker =
            (self.start)(application).map_err(|error| Trouble::Down(format!("{error:#}")))?;
        match worker.reply(START)? {
            Reply::Ready => {}
            Reply::Failed { message, .. } => return Err(Trouble::Down(message)),
            reply => return Err(Trouble::Down(format!("unexpected reply {reply:?}"))),
        }
        match worker.ask(request, self.timeout)? {
            Reply::Gone => Err(Trouble::Down("it ended after it started".to_owned())),
            reply => {
                self.worker = Some(worker);
                Ok(reply)
            }
        }
    }
}

#[cfg(windows)]
pub use worker::worker;

#[cfg(windows)]
mod worker {
    use super::*;
    use crate::office_com::{Apartment, Handle, call, get, isolated_application, processes, prop};
    use crate::office_desktop::Desktop;
    use crate::{office_conversion, rights_management};
    use anyhow::{Context, Result, ensure};
    use std::{
        path::Path,
        sync::{Arc, Mutex, PoisonError},
    };
    use windows::Win32::System::Com::IDispatch;

    /// The application this worker started.
    struct Running {
        application: IDispatch,
        kind: Application,
        /// Ends the application when it is closed.
        _job: Handle,
        /// The documents it opened by itself as it started.
        own: i32,
        /// Whether every original given to it was closed again.
        clean: bool,
    }

    impl Running {
        fn start(kind: Application, desktop: &Desktop) -> Result<Self> {
            let (prog_id, executable) = kind.program();
            let (application, job) = isolated_application(prog_id, executable)?;
            // Elsewhere it could hold the user's documents when it is ended.
            ensure!(
                on(desktop, executable)?,
                "{} did not start on the desktop ARP made for it",
                kind.name()
            );
            let own = documents(&application, kind)?;
            Ok(Self {
                application,
                kind,
                _job: job,
                own,
                clean: true,
            })
        }

        /// Whether it can take another original: it answers, and has none open,
        /// which would change how Excel calculates the next one.
        fn usable(&self) -> bool {
            self.clean
                && documents(&self.application, self.kind).is_ok_and(|count| count <= self.own)
        }

        fn answer(&mut self, request: &Request) -> Reply {
            let (source, read_only) = match request {
                Request::Unprotect { source, .. } => (source, false),
                Request::Convert { source, .. } => (source, true),
            };
            let document = match rights_management::office::open(
                &self.application,
                self.kind,
                source,
                read_only,
            ) {
                Ok(document) => document,
                Err(error) => return failed(Stage::Open, &error),
            };
            let reply = match request {
                Request::Unprotect { output, .. } => rights_management::office::unprotect_open(
                    self.kind,
                    &document,
                    Path::new(output),
                )
                .map_or_else(|error| failed(Stage::Unprotect, &error), Reply::Unprotected),
                Request::Convert { format, output, .. } => {
                    office_conversion::office::save(&document, self.kind, format, output)
                        .map_or_else(|error| failed(Stage::Save, &error), Reply::Converted)
                }
            };
            self.clean &= rights_management::office::close(&document, self.kind).is_ok();
            reply
        }

        fn quit(self) {
            // A stuck call is ended by the parent killing this worker, which
            // closes the job handle and its Office process.
            let _ = call(&self.application, "Quit", vec![]);
        }
    }

    /// Whether the application `executable`, just started, has its windows on
    /// `desktop`.
    fn on(desktop: &Desktop, executable: &str) -> Result<bool> {
        let running = processes(executable)?;
        let started = Instant::now();
        loop {
            let windows = desktop.windows();
            if windows
                .iter()
                .any(|window| running.contains(&window.process))
            {
                return Ok(true);
            }
            if started.elapsed() >= Duration::from_secs(10) {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The original the application is at, and the windows shown meanwhile.
    #[derive(Default)]
    struct Turn {
        asked: bool,
        shown: Shown,
    }

    fn tell(reply: &Reply) -> Result<()> {
        let mut line = serde_json::to_vec(reply)?;
        line.push(b'\n');
        let mut output = std::io::stdout().lock();
        output.write_all(&line)?;
        Ok(output.flush()?)
    }

    /// Gives up the original of `turn` once a window that asks something
    /// stands on `desktop`.
    fn watch(desktop: &Desktop, turn: &Mutex<Turn>) {
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let mut turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
            if !turn.asked {
                continue;
            }
            let mut windows = desktop.windows();
            windows.retain(|window| window.asks());
            let visible: Vec<isize> = windows.iter().map(|window| window.handle).collect();
            let Some(standing) = turn.shown.standing(&visible, Instant::now()) else {
                continue;
            };
            let title = windows
                .into_iter()
                .find(|window| window.handle == standing)
                .map(|window| window.title)
                .unwrap_or_default();
            turn.asked = false;
            let _ = tell(&Reply::Blocked(title));
            return;
        }
    }

    fn failed(stage: Stage, error: &anyhow::Error) -> Reply {
        Reply::Failed {
            stage,
            message: format!("{error:#}"),
        }
    }

    /// How many documents `application` has open.
    fn documents(application: &IDispatch, kind: Application) -> Result<i32> {
        let collection = match kind {
            Application::Excel => "Workbooks",
            Application::Word => "Documents",
            Application::PowerPoint => "Presentations",
        };
        get(&prop(application, collection)?, "Count")?.int()
    }

    /// Runs the application named `application` for the requests on standard
    /// input, until it is closed.
    pub fn worker(application: &str) -> Result<()> {
        let kind = Application::named(application)
            .with_context(|| format!("unknown Office application {application}"))?;
        let desktop = Desktop::enter()?;
        let _apartment = Apartment::new()?;
        let mut running = match Running::start(kind, &desktop) {
            Ok(running) => running,
            Err(error) => return tell(&failed(Stage::Start, &error)),
        };
        tell(&Reply::Ready)?;
        let turn = Arc::new(Mutex::new(Turn::default()));
        let watched = turn.clone();
        std::thread::spawn(move || watch(&desktop, &watched));
        let turn = || turn.lock().unwrap_or_else(PoisonError::into_inner);
        for line in std::io::stdin().lock().lines() {
            let request = serde_json::from_str(&line?)?;
            // Watched from here on: it may not even tell whether it is usable.
            *turn() = Turn {
                asked: true,
                shown: Shown::default(),
            };
            let usable = running.usable();
            let reply = if usable {
                running.answer(&request)
            } else {
                Reply::Gone
            };
            // Given up meanwhile, it was replied to.
            if !std::mem::take(&mut turn().asked) {
                break;
            }
            tell(&reply)?;
            if !usable {
                break;
            }
        }
        running.quit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc, sync::mpsc::Sender};

    /// A worker that answers each request with the next of `script`, and with
    /// nothing, staying silent or ending, once told so.
    #[derive(Clone, Copy)]
    enum Act {
        Answer,
        Gone,
        Blocked,
        Silent,
        End,
    }

    struct Fake {
        script: Vec<Act>,
        replies: Option<Sender<Reply>>,
    }

    impl Write for Fake {
        fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
            let request: Request = serde_json::from_slice(line).unwrap();
            let Request::Unprotect { source, .. } = request else {
                panic!("{request:?}");
            };
            match self.script.remove(0) {
                Act::Answer => {
                    let _ = self
                        .replies
                        .as_ref()
                        .unwrap()
                        .send(Reply::Unprotected(vec![source]));
                }
                Act::Gone => {
                    let _ = self.replies.as_ref().unwrap().send(Reply::Gone);
                }
                Act::Blocked => {
                    let blocked = Reply::Blocked("Sign in".into());
                    let _ = self.replies.as_ref().unwrap().send(blocked);
                }
                Act::Silent => {}
                Act::End => self.replies = None,
            }
            Ok(line.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Office whose starts follow `scripts`, and the applications started.
    fn office(scripts: &[&[Act]]) -> (Office, Rc<RefCell<Vec<Application>>>) {
        let started = Rc::new(RefCell::new(vec![]));
        let mut scripts: Vec<Vec<Act>> = scripts.iter().rev().map(|s| s.to_vec()).collect();
        let seen = started.clone();
        let start = move |application| {
            seen.borrow_mut().push(application);
            let (sender, replies) = channel();
            sender.send(Reply::Ready).unwrap();
            Ok(Worker {
                application,
                requests: Some(Box::new(Fake {
                    script: scripts.pop().expect("a start the test expects"),
                    replies: Some(sender),
                })),
                replies,
                process: None,
                log: None,
            })
        };
        let office = Office {
            start: Box::new(start),
            timeout: Duration::from_millis(50),
            ..Office::default()
        };
        (office, started)
    }

    fn ask(office: &mut Office, application: Application, name: &str) -> Result<String, Trouble> {
        let request = Request::Unprotect {
            source: name.into(),
            output: "out".into(),
        };
        office.ask(application, &request).map(|reply| match reply {
            Reply::Unprotected(mut removed) => removed.remove(0),
            reply => panic!("{reply:?}"),
        })
    }

    #[test]
    fn an_application_starts_once_for_all_its_originals() {
        use Act::Answer;
        use Application::{Excel, Word};
        let (mut office, started) = office(&[&[Answer, Answer, Answer], &[Answer, Answer]]);
        for (application, name) in [
            (Excel, "a"),
            (Excel, "b"),
            (Excel, "c"),
            (Word, "d"),
            (Word, "e"),
        ] {
            assert_eq!(ask(&mut office, application, name).unwrap(), name);
        }
        assert_eq!(*started.borrow(), [Excel, Word]);
        assert_eq!(office.launched(), 2);
    }

    #[test]
    fn an_original_meant_for_an_application_that_went_away_is_given_to_a_new_one() {
        use Act::{Answer, Gone};
        let (mut office, started) = office(&[&[Answer, Gone], &[Answer]]);
        for name in ["a", "b"] {
            assert_eq!(ask(&mut office, Application::Word, name).unwrap(), name);
        }
        assert_eq!(started.borrow().len(), 2);
    }

    #[test]
    fn an_original_that_ends_or_blocks_its_application_fails_alone() {
        use Act::{Answer, Blocked, End, Silent};
        let (mut office, started) = office(&[&[Answer, End], &[Silent], &[Blocked], &[Answer]]);
        assert_eq!(ask(&mut office, Application::Excel, "a").unwrap(), "a");
        assert!(matches!(
            ask(&mut office, Application::Excel, "b"),
            Err(Trouble::Down(_))
        ));
        assert!(matches!(
            ask(&mut office, Application::Excel, "c"),
            Err(Trouble::TimedOut)
        ));
        assert!(matches!(
            ask(&mut office, Application::Excel, "d"),
            Err(Trouble::Blocked(title)) if title == "Sign in"
        ));
        assert_eq!(ask(&mut office, Application::Excel, "e").unwrap(), "e");
        assert_eq!(started.borrow().len(), 4);
    }

    #[test]
    fn only_a_window_that_stays_blocks_an_original() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut shown = Shown::default();
        assert_eq!(shown.standing(&[1], at(0)), None);
        assert_eq!(shown.standing(&[1, 2], at(20)), None);
        // Closed and shown again, it stands from then on.
        assert_eq!(shown.standing(&[2], at(29)), None);
        assert_eq!(shown.standing(&[1, 2], at(31)), None);
        assert_eq!(shown.standing(&[1, 2], at(50)), Some(2));
    }

    #[test]
    fn an_application_gone_at_once_is_not_started_again() {
        let (mut office, started) = office(&[&[Act::Gone]]);
        assert!(matches!(
            ask(&mut office, Application::Excel, "a"),
            Err(Trouble::Down(_))
        ));
        assert_eq!(started.borrow().len(), 1);
    }
}
