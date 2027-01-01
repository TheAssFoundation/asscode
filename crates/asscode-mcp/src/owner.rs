//! Reaching the owner: questions, messages, and a folder opened on their screen.
use super::*;

/// open_path: at most this many folders opened per minute (so a model cannot fill the screen with windows).
const OPENS_PER_MINUTE: usize = 3;

/// tell_owner: at most this many messages per minute.
const MESSAGES_PER_MINUTE: usize = 3;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OpenArgs {
    #[schemars(description = "Workspace path of a folder (or of a file, whose folder is opened)")]
    pub path: String,
    #[schemars(description = "Seconds to wait for the AssCode window (default 15)")]
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct TellArgs {
    #[schemars(description = "What to tell the owner, at most 300 characters, plain text")]
    pub message: String,
    #[schemars(description = "Also say it aloud on the owner's speakers")]
    #[serde(default)]
    pub speak: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OwnerOption {
    #[schemars(
        description = "Short label (1-5 words). Put your recommended option first and end its label with (Recommended)"
    )]
    pub label: String,
    #[schemars(description = "One sentence on what this option means or what follows from it")]
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OneQuestion {
    #[schemars(description = "The decision you need, as one clear question that can be understood on its own")]
    pub question: String,
    #[schemars(description = "2 to 6 concrete options; the owner can also type their own answer")]
    pub options: Vec<OwnerOption>,
    #[schemars(description = "Whether the owner may pick more than one option (default false)")]
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AskArgs {
    #[schemars(description = "For a single decision: the decision you need, as one clear question")]
    pub question: Option<String>,
    #[schemars(
        description = "For a single decision: 2 to 6 concrete options; the owner can also type their own answer"
    )]
    #[serde(default)]
    pub options: Vec<OwnerOption>,
    #[schemars(description = "For a single decision: whether the owner may pick more than one option (default false)")]
    #[serde(default)]
    pub multiple: bool,
    #[schemars(
        description = "For 2 to 6 decisions: all of them, instead of question and options. The owner sees them in one window and answers them in one go"
    )]
    #[serde(default)]
    pub questions: Vec<OneQuestion>,
    #[schemars(
        description = "How long to wait for the answer in seconds (default and maximum 600, plus 300 for each further question, at most 1800)"
    )]
    pub timeout_secs: Option<u64>,
}

impl AskArgs {
    /// The decisions in order, whichever way they were given.
    fn asks(self) -> std::result::Result<Vec<asscode_store::questions::Ask>, String> {
        let one = |question: String, options: Vec<OwnerOption>, multiple: bool| asscode_store::questions::Ask {
            question,
            options: options
                .into_iter()
                .map(|option| asscode_store::questions::Choice { label: option.label, description: option.description })
                .collect(),
            multiple,
        };
        match (self.question, self.questions.is_empty()) {
            (Some(question), true) => Ok(vec![one(question, self.options, self.multiple)]),
            (None, false) if self.options.is_empty() => {
                Ok(self.questions.into_iter().map(|each| one(each.question, each.options, each.multiple)).collect())
            }
            (None, true) => Err("give question and options, or questions".into()),
            _ => Err("give either question and options, or questions with their own options, not both".into()),
        }
    }
}

/// What the model is told about one decision.
fn owner_said(answer: Option<asscode_store::questions::Answer>, wait: Duration) -> String {
    match answer {
        Some(answer) if answer.skipped => {
            "The owner chose not to answer this. Decide yourself, and say clearly what you assumed.".to_owned()
        }
        Some(answer) => {
            let mut text = String::new();
            if !answer.chosen.is_empty() {
                text.push_str(&format!("The owner chose: {}.", answer.chosen.join("; ")));
            }
            if !answer.text.trim().is_empty() {
                text.push_str(&format!(
                    "{}The owner wrote: {}",
                    if text.is_empty() { "" } else { " " },
                    answer.text.trim()
                ));
            }
            text
        }
        None => format!(
            "The owner did not answer within {} seconds, so the question was withdrawn. Carry on with what does not \
             depend on it, decide yourself where you must, and say clearly what you assumed.",
            wait.as_secs()
        ),
    }
}

impl AssCodeTools {
    pub(crate) fn tell(&self, args: &TellArgs) -> std::result::Result<String, String> {
        use asscode_store::{announcements, settings};
        let store = &self.state.store;
        let message = announcements::clean(&args.message).map_err(|error| error.to_string())?;
        // Counted before asking, so a model cannot pester the owner with the question either.
        {
            let mut told = self.state.told.lock().map_err(|_| "internal error")?;
            told.retain(|time| time.elapsed() < Duration::from_secs(60));
            if told.len() >= MESSAGES_PER_MINUTE {
                return Err(format!("at most {MESSAGES_PER_MINUTE} messages per minute; try again later"));
            }
            told.push(std::time::Instant::now());
        }
        if !settings::load(store).announce {
            let granted = settings::request(store, "announce", &message).ok().is_some_and(|id| {
                let asked = std::time::Instant::now();
                while asked.elapsed() < NETWORK_QUESTION_WAIT && settings::is_pending(store, &id) {
                    std::thread::sleep(Duration::from_millis(300));
                }
                settings::load(store).announce
            });
            if !granted {
                return Err("the owner does not let models notify or speak to them, or did not answer; do not work \
                            around it, put the message in your answer instead"
                    .into());
            }
        }
        let id = announcements::request(store, &message, args.speak).map_err(|error| error.to_string())?;
        let asked = std::time::Instant::now();
        // Taking it needs an open window; speaking it takes as long as it takes (the window stops it after 45 s).
        let mut taken = false;
        let outcome = loop {
            if let Some(outcome) = announcements::take_outcome(store, &id) {
                break outcome;
            }
            if !taken && asked.elapsed() > Duration::from_secs(5) {
                if announcements::withdraw(store, &id) {
                    return Err("the owner was not told: the AssCode window is not open, or still busy with an \
                                earlier message"
                        .into());
                }
                taken = true;
            }
            if asked.elapsed() > Duration::from_secs(60) {
                return Err("the AssCode window did not say whether the owner was told".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        match (outcome.shown, outcome.spoken) {
            (false, false) => Err(format!("the owner was not told: {}", outcome.error)),
            (shown, spoken) => {
                let did = match (shown, spoken) {
                    (true, true) => "shown and spoken",
                    (true, false) => "shown",
                    _ => "spoken",
                };
                let problem = if outcome.error.is_empty() { String::new() } else { format!(" ({})", outcome.error) };
                Ok(format!("{did} to the owner{problem}"))
            }
        }
    }
}

#[tool_router(router = owner_tools, vis = "pub(crate)")]
impl AssCodeTools {
    #[tool(
        description = "Ask the owner to decide something, with 2-6 concrete options (recommended one first, marked (Recommended)); the owner can also type an answer or skip. Several decisions: ask them all in ONE call with questions, so the owner can answer them in one go; never one call after another. Use it for genuine decisions that are the owner's to make (what something should do, look or feel like, which of several reasonable directions to take), not for things you can find out with the other tools. Waits up to 10 minutes for the answer, longer for several questions."
    )]
    pub(crate) fn ask_owner(&self, Parameters(args): Parameters<AskArgs>) -> Result<CallToolResult, McpError> {
        let short = |text: &str| text.chars().take(200).collect::<String>();
        let log = if args.questions.is_empty() {
            json!({"question": short(args.question.as_deref().unwrap_or_default()), "options": args.options.len()})
        } else {
            json!({"questions": args.questions.iter().map(|each| short(&each.question)).collect::<Vec<_>>()})
        };
        let limit = (600 + 300 * args.questions.len().saturating_sub(1) as u64).min(1800);
        let wait = Duration::from_secs(args.timeout_secs.unwrap_or(limit).clamp(5, limit));
        let store = &self.state.store;
        let origin = self.state.undo.parent().map(Path::to_path_buf).unwrap_or_default();
        let asked = args.asks().and_then(|asks| {
            let texts: Vec<String> = asks.iter().map(|ask| ask.question.trim().to_owned()).collect();
            let ids = asscode_store::questions::ask_all(store, asks, &origin).map_err(|error| format!("{error:#}"))?;
            Ok((texts, ids))
        });
        let (texts, ids) = match asked {
            Ok(asked) => asked,
            Err(error) => return self.finish("ask_owner", log, Err(error)),
        };
        let started = std::time::Instant::now();
        let mut answers: Vec<Option<asscode_store::questions::Answer>> = vec![None; ids.len()];
        loop {
            let late = started.elapsed() >= wait;
            for (id, answer) in ids.iter().zip(&mut answers).filter(|(_, answer)| answer.is_none()) {
                *answer = if late {
                    asscode_store::questions::withdraw(store, id)
                } else {
                    asscode_store::questions::take_answer(store, id)
                };
            }
            if late || answers.iter().all(Option::is_some) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if let [_] = ids[..] {
            return self.finish("ask_owner", log, Ok(owner_said(answers.remove(0), wait)));
        }
        let said: Vec<(String, String)> =
            texts.into_iter().zip(answers).map(|(text, answer)| (text, owner_said(answer, wait))).collect();
        let list = |question: usize, answer: usize| {
            let cut = |text: &str, most: usize| match text.char_indices().nth(most) {
                Some((end, _)) => format!("{}…", &text[..end]),
                None => text.to_owned(),
            };
            let lines = said.iter().enumerate().map(|(index, (asked, said))| {
                format!("{}. {}\n   {}", index + 1, cut(asked, question), cut(said, answer))
            });
            lines.collect::<Vec<_>>().join("\n")
        };
        // A continued job or chat reads the owner's decisions from the record. `finish` keeps only the size of a long
        // result and a record holds 2,000 characters, so each decision gets its share of them.
        self.record("ask_owner", log, "ok", &list(80, 230));
        ok(list(usize::MAX, usize::MAX))
    }

    #[tool(
        description = "Show the owner a folder in their file manager (their desktop's normal file manager window). Give a workspace path; for a file, its folder is opened (files themselves are never opened or run). Use it when the owner asks to see where something is. At most 3 per minute. Needs the AssCode window to be open."
    )]
    pub(crate) fn open_path(&self, Parameters(args): Parameters<OpenArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"path": args.path});
        let wait = Duration::from_secs(args.timeout_secs.unwrap_or(15).clamp(2, 30));
        let result = (|| -> std::result::Result<String, String> {
            let relative = if args.path == "." { PathBuf::new() } else { self.relative(&args.path)? };
            let view = self.view();
            if view.hidden(&relative) {
                return Err("no such file or folder in the workspace".into());
            }
            // Symlinks resolved first; the real place must be inside one of the owner's folders.
            let real = self.existing(&relative)?;
            let folder = if real.is_dir() { real } else { real.parent().ok_or("no folder")?.to_path_buf() };
            let profile = &self.state.profile;
            let inside = folder.strip_prefix(self.workspace()).map(Path::to_path_buf).ok();
            if !profile.contains(&folder) || inside.as_deref().is_some_and(|inside| view.hidden(inside)) {
                return Err("only folders inside the owner's folders can be opened".into());
            }
            {
                let mut opened = self.state.opened.lock().map_err(|_| "internal error")?;
                opened.retain(|time| time.elapsed() < Duration::from_secs(60));
                if opened.len() >= OPENS_PER_MINUTE {
                    return Err(format!(
                        "at most {OPENS_PER_MINUTE} folders can be opened per minute; try again later"
                    ));
                }
                opened.push(std::time::Instant::now());
            }
            let store = &self.state.store;
            let id = asscode_store::opens::request(store, &folder).map_err(|error| error.to_string())?;
            let asked = std::time::Instant::now();
            let outcome = loop {
                if let Some(outcome) = asscode_store::opens::take_outcome(store, &id) {
                    break Some(outcome);
                }
                if asked.elapsed() >= wait {
                    break asscode_store::opens::withdraw(store, &id);
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            let shown = inside
                .filter(|inside| !inside.as_os_str().is_empty())
                .map_or_else(|| ".".to_owned(), |inside| inside.display().to_string());
            match outcome {
                Some(outcome) if outcome.opened => Ok(format!("opened {shown} in the owner's file manager")),
                Some(outcome) => Err(format!("the AssCode window did not open it: {}", outcome.error)),
                None => {
                    Err("nothing was opened: the AssCode window is not open (it opens folders for the owner)".into())
                }
            }
        })();
        self.finish("open_path", log, result)
    }

    #[tool(
        description = "Show the owner a short desktop notification and, with speak, say the same words aloud on their speakers. Use it only when the task or the owner asks to be notified or spoken to. At most 3 per minute. Needs the owner's setting; AssCode asks the owner if it is off. Needs the AssCode window to be open."
    )]
    pub(crate) fn tell_owner(&self, Parameters(args): Parameters<TellArgs>) -> Result<CallToolResult, McpError> {
        let log = json!({"message": args.message.chars().take(300).collect::<String>(), "speak": args.speak});
        let result = self.tell(&args);
        self.finish("tell_owner", log, result)
    }
}
