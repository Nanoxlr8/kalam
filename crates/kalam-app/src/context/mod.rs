//! What is the user standing on? Win32 facts at once, UI Automation on a thread that may be abandoned if an app hangs it.
//!
//! Every [`ContextThread::read`] is answered exactly once, with the best that is known by then: within 800 ms, or within
//! a second when a selection is needed. Asked again for the same dictation (at key-up), the later answer replaces the
//! earlier one.
pub mod apps;
pub mod field;
pub mod uia;
pub mod win32;

use self::apps::Ask;
use self::uia::Uia;
use self::win32::Focus;
use crate::insert;
use kalam_core::{Field, FieldState, JobId, Target};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct ContextReady {
    pub id: JobId,
    pub target: Target,
    pub field: Field,
}

#[derive(Clone, Debug, Default)]
pub struct ReadOptions {
    /// `Settings::read_context`: look into the field. False = window facts only, no UI Automation at all.
    pub text: bool,
    /// Exe names of the app rules marked private: treated as if `text` were false.
    pub private: Vec<String>,
    /// A voice edit: if the app does not show its selection, copy it (once per id) and put the clipboard back.
    pub selection: bool,
}

const DEADLINE: Duration = Duration::from_millis(800);
/// A voice edit also needs time for the copy.
const DEADLINE_FOR_SELECTION: Duration = Duration::from_millis(350);
const COPYING: Duration = Duration::from_millis(600);
/// A browser that was never asked before needs this long to build its first answer.
const WAKING: Duration = Duration::from_millis(400);
const PING: Duration = Duration::from_millis(80);
/// Later dictations are not kept waiting by a pile of old questions.
const BACKLOG: usize = 2;

/// Who is in front, without asking the app anything. Under a millisecond; safe on any thread.
pub fn target_now() -> Target {
    win32::target_now().0
}

/// Cheap to clone, callable from any thread, never blocks.
#[derive(Clone)]
pub struct ContextThread {
    inbox: Sender<Message>,
}

enum Message {
    Read(JobId, ReadOptions),
    /// UI Automation came back for question number `.0`.
    Answer(u64, Option<Field>),
    Selected(Box<ContextReady>, Option<String>),
    Stop,
}

impl ContextThread {
    /// `on_ready` is called on the context thread.
    pub fn spawn(on_ready: impl Fn(ContextReady) + Send + 'static) -> std::io::Result<ContextThread> {
        let (inbox, messages) = channel();
        let reader = Reader {
            on_ready: Box::new(on_ready),
            answers: inbox.clone(),
            uia: None,
            waiting: VecDeque::new(),
            asked: None,
            serial: 0,
            last_id: 0,
        };
        std::thread::Builder::new().name("kalam-context".into()).stack_size(512 * 1024).spawn(move || reader.run(&messages))?;
        Ok(ContextThread { inbox })
    }

    pub fn read(&self, id: JobId, options: ReadOptions) {
        let _ = self.inbox.send(Message::Read(id, options));
    }

    pub fn shutdown(&self) {
        let _ = self.inbox.send(Message::Stop);
    }
}

/// Something only UI Automation can answer.
struct Question {
    id: JobId,
    target: Target,
    /// What is known without it.
    plain: Field,
    ask: Ask,
    copy_selection: bool,
    until: Instant,
}

struct Reader {
    on_ready: Box<dyn Fn(ContextReady) + Send>,
    answers: Sender<Message>,
    /// Made on first use.
    uia: Option<Uia>,
    waiting: VecDeque<Question>,
    /// The question the worker has now, and its number.
    asked: Option<(u64, Question)>,
    serial: u64,
    last_id: JobId,
}

impl Reader {
    fn run(mut self, messages: &Receiver<Message>) {
        loop {
            let message = match &self.asked {
                Some((_, question)) => messages.recv_timeout(question.until.saturating_duration_since(Instant::now())),
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(Message::Read(id, options)) => {
                    // One odd window must not end context for the rest of the day.
                    if catch_unwind(AssertUnwindSafe(|| self.look(id, &options))).is_err() {
                        (self.on_ready)(ContextReady { id, target: Target::default(), field: Field::default() });
                    }
                }
                Ok(Message::Answer(serial, field)) => {
                    if let Some((_, question)) = self.asked.take_if(|(number, _)| *number == serial) {
                        self.reply(question, field);
                    }
                }
                Ok(Message::Selected(mut ready, selection)) => {
                    ready.field.selection = selection;
                    (self.on_ready)(*ready);
                }
                Err(RecvTimeoutError::Timeout) => self.give_up(),
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
            self.ask_next();
        }
    }

    /// Window facts are taken at once, whatever the worker is busy with: a moment later the user may be elsewhere.
    fn look(&mut self, id: JobId, options: &ReadOptions) {
        let (target, focus) = win32::target_now();
        let is_again = self.last_id == id;
        self.last_id = id;
        let may_look = options.text && !options.private.iter().any(|exe| exe.eq_ignore_ascii_case(&target.exe));
        let copy_selection = options.selection && !is_again;
        let mut ask = win32::questions_for(&target);
        if target.elevated || !may_look || uia::is_struck_out(&target.exe) || (ask == Ask::Late && !is_again && !copy_selection) {
            ask = Ask::Nothing;
        }
        let simple = simple_field(&target, &focus, may_look || copy_selection);
        let is_simple = simple.is_some();
        let plain = simple.unwrap_or_else(|| win32::plain_field(&target, &focus));
        let until = Instant::now() + if copy_selection { DEADLINE_FOR_SELECTION } else { DEADLINE };
        let is_settled = is_simple || ask == Ask::Nothing || plain.state == FieldState::NotText;
        let question = Question { id, target, plain, ask, copy_selection: copy_selection && !is_simple, until };
        if is_settled {
            self.reply(question, None);
            return;
        }
        self.waiting.push_back(question);
        while self.waiting.len() > BACKLOG {
            if let Some(old) = self.waiting.pop_front() {
                self.reply(old, None);
            }
        }
    }

    fn ask_next(&mut self) {
        while self.asked.is_none() {
            let Some(question) = self.waiting.pop_front() else { return };
            if Instant::now() >= question.until || !win32::is_responsive(question.target.hwnd, PING) {
                self.reply(question, None);
                continue;
            }
            self.serial += 1;
            let (serial, answers) = (self.serial, self.answers.clone());
            let (target, ask) = (question.target.clone(), question.ask);
            let patience = if question.copy_selection { WAKING / 2 } else { WAKING };
            let job = move |session: &uia::Session| {
                let _ = answers.send(Message::Answer(serial, session.read(&target, ask, patience)));
            };
            if self.uia.get_or_insert_with(Uia::start).ask(job) {
                self.asked = Some((serial, question));
            } else {
                self.uia = None;
                self.reply(question, None);
            }
        }
    }

    /// The app keeps the worker. It gets to keep it; the next question starts a new one.
    fn give_up(&mut self) {
        if let Some((_, question)) = self.asked.take() {
            uia::strike(&question.target.exe);
            self.uia = None;
            self.reply(question, None);
        }
    }

    fn reply(&self, question: Question, answer: Option<Field>) {
        let Question { id, target, plain, copy_selection, .. } = question;
        let field = match answer {
            Some(field) => Field { caret: plain.caret.or(field.caret), ..field },
            None => plain,
        };
        let needs_copy = copy_selection && field.selection.is_none() && !matches!(field.state, FieldState::Password | FieldState::NotText);
        let ready = ContextReady { id, target, field };
        if !needs_copy {
            (self.on_ready)(ready);
            return;
        }
        let answers = self.answers.clone();
        insert::copy_selection(ready.target.clone(), COPYING, move |selection| {
            let _ = answers.send(Message::Selected(Box::new(ready), selection));
        });
    }
}

/// Classic edit controls answer window messages, which is faster and more exact than UI Automation.
fn simple_field(target: &Target, focus: &Focus, read_text: bool) -> Option<Field> {
    if target.elevated || target.focus_hwnd == 0 || !insert::rules::is_edit_control(&target.focus_class) {
        return None;
    }
    let read_text = read_text && win32::is_responsive(target.hwnd, PING);
    Some(win32::edit_field(target.focus_hwnd, &target.focus_class, read_text, focus))
}

/// Everything there is to know about a field without UI Automation.
pub(crate) fn field_without_uia(target: &Target, focus: &Focus) -> Field {
    simple_field(target, focus, true).unwrap_or_else(|| win32::plain_field(target, focus))
}
