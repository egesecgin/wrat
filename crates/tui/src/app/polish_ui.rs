//! The clean-up screen: AI backend, style, instructions, and the three lists
//! that shape every take: the dictionary, replacements and styles per app,
//! each edited in place in a table with an input line.

use super::*;
use crate::config::{AppStyle, CleanMode};
use crate::polish;

pub const POLISH_ROWS: usize = 10;

#[derive(Default)]
pub struct PolishUi {
    pub sel: usize,
    /// Typing into a field: 0 model, 1 instructions, 2 server URL.
    pub typing: Option<u8>,
    /// What the backend offers, filled in by a background thread.
    pub models: Arc<Mutex<Vec<String>>>,
    /// The result of "try it" (`t`), None while it runs.
    pub trial: Arc<Mutex<Option<Result<String, String>>>>,
    pub trying: bool,
    /// Keys go to the list beside the rows (dictionary, replacements or
    /// styles per app, whichever row is selected).
    pub list_focus: bool,
    /// The selected entry of each list.
    pub list_sel: [usize; 3],
    /// The input line under the list, while something is typed into it.
    pub input: Option<ListInput>,
    /// The apps running now, (name, bundle id), to add a rule for with tab.
    pub running: Arc<Mutex<Vec<(String, String)>>>,
    /// What the last change to a list did, shown until the next key.
    pub note: Option<String>,
}

/// The three lists of the clean-up screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListKind {
    Words,
    Replacements,
    Apps,
}

impl ListKind {
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn title(self) -> &'static str {
        match self {
            ListKind::Words => "dictionary",
            ListKind::Replacements => "replacements",
            ListKind::Apps => "styles per app",
        }
    }

    /// Where import and export go unless another path is typed.
    fn default_file(self) -> &'static str {
        match self {
            ListKind::Words => "~/wrat-dictionary.txt",
            ListKind::Replacements => "~/wrat-replacements.txt",
            ListKind::Apps => "~/wrat-app-styles.json",
        }
    }
}

/// What the input line is for.
#[derive(Clone, Debug, PartialEq)]
pub enum InputFor {
    /// A word to add, or the word at this place, edited.
    Word(Option<usize>),
    /// The phrase of a replacement (new, or the one at this place).
    Say(Option<usize>),
    /// Then its text.
    Text {
        say: String,
        at: Option<usize>,
    },
    /// An app to give a rule.
    App,
    /// A rule's own instructions.
    Instructions(usize),
    Import,
    Export,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListInput {
    pub kind: ListKind,
    pub what: InputFor,
    pub text: String,
}

impl ListInput {
    /// The label in front of the field.
    pub fn label(&self) -> &'static str {
        match self.what {
            InputFor::Word(None) => "add",
            InputFor::Word(Some(_)) => "edit",
            InputFor::Say(_) => "you say",
            InputFor::Text { .. } => "it becomes",
            InputFor::App => "app",
            InputFor::Instructions(_) => "instructions",
            InputFor::Import => "import from",
            InputFor::Export => "export to",
        }
    }
}

/// The clean mode as the clean-up screen shows it.
pub fn clean_label(mode: CleanMode) -> &'static str {
    match mode {
        CleanMode::Always => "every take",
        CleanMode::Key => "on a key",
        CleanMode::Off => "off",
    }
}

/// The next clean mode, in the order the screen lists them.
fn step_clean(mode: CleanMode, dir: i32) -> CleanMode {
    const ORDER: [CleanMode; 3] = [CleanMode::Always, CleanMode::Key, CleanMode::Off];
    let i = ORDER.iter().position(|m| *m == mode).unwrap_or(0) as i32;
    ORDER[(i + dir).rem_euclid(3) as usize]
}

/// "~/x" with the home folder spelled out.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// The language of a rule as shown: empty follows the setting for every app.
pub fn rule_language(rule: &AppStyle) -> &str {
    match rule.translate.as_str() {
        "" => "as set",
        "off" => "as spoken",
        lang => lang,
    }
}

/// The style of a rule as shown.
pub fn rule_style(rule: &AppStyle) -> &str {
    if rule.style.is_empty() {
        "as set"
    } else {
        &rule.style
    }
}

/// The sentence "try it" cleans up, showing off what a rewrite does.
const TRIAL_TEXT: &str = "um so the the meeting is on tuesday at two actually no at three and \
we need to uh bring first the slides second the budget and third the the contract comma ok";

pub fn polish_trial_text() -> &'static str {
    TRIAL_TEXT
}

impl App {
    pub(crate) fn open_polish(&mut self) {
        self.polish_ui.sel = 0;
        self.screen = Screen::Polish;
        self.refresh_polish_models();
    }

    pub(crate) fn refresh_polish_models(&mut self) {
        let setup = polish::Setup::from_cfg(&self.cfg, None);
        let models = self.polish_ui.models.clone();
        if let Ok(mut m) = models.lock() {
            m.clear();
        }
        std::thread::spawn(move || {
            let found = polish::list_models(&setup);
            if let Ok(mut m) = models.lock() {
                *m = found;
            }
        });
    }

    /// Once a backend has said what it offers, start on something quick unless
    /// you already chose. Also stops a local backend pointing at a model you
    /// don't have.
    pub(crate) fn polish_default_model(&mut self) {
        let backend = &self.cfg.polish.backend;
        if self.screen != Screen::Polish
            || backend.is_empty()
            || self.cfg.polish.models.contains_key(backend)
        {
            return;
        }
        let models = self
            .polish_ui
            .models
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        if let Some(model) = polish::pick_quick(&models) {
            self.cfg.polish.models.insert(backend.clone(), model);
            self.cfg.save();
        }
    }

    /// The list the selected row stands for, if it is one of the three.
    pub fn polish_list(&self) -> Option<ListKind> {
        match self.polish_ui.sel {
            7 => Some(ListKind::Words),
            8 => Some(ListKind::Replacements),
            9 => Some(ListKind::Apps),
            _ => None,
        }
    }

    /// How long a list is.
    pub fn list_len(&self, kind: ListKind) -> usize {
        let p = &self.cfg.polish;
        match kind {
            ListKind::Words => p.dictionary.len(),
            ListKind::Replacements => p.replacements.len(),
            ListKind::Apps => p.apps.len(),
        }
    }

    /// A running app whose name or bundle id starts with what is typed, the
    /// `skip`-th of them: what tab completes to.
    pub fn app_suggestion(&self, typed: &str, skip: usize) -> Option<(String, String)> {
        let typed = typed.trim().to_lowercase();
        if typed.is_empty() {
            return None;
        }
        let running = self.polish_ui.running.lock().ok()?;
        let hits: Vec<&(String, String)> = running
            .iter()
            .filter(|(name, id)| {
                name.to_lowercase().starts_with(&typed) || id.to_lowercase().starts_with(&typed)
            })
            .collect();
        if hits.is_empty() {
            return None;
        }
        hits.get(skip % hits.len()).map(|h| (*h).clone())
    }

    fn fetch_running_apps(&mut self) {
        let slot = self.polish_ui.running.clone();
        if slot.lock().map(|r| !r.is_empty()).unwrap_or(true) {
            return;
        }
        std::thread::spawn(move || {
            let apps = crate::paste::running_apps();
            if let Ok(mut r) = slot.lock() {
                *r = apps;
            }
        });
    }

    pub fn polish_rows(&self) -> Vec<(&'static str, String)> {
        let p = &self.cfg.polish;
        let count = |n: usize, one: &str, many: &str| match n {
            0 => "none yet".to_string(),
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        let cut = |s: &str| {
            if s.trim().is_empty() {
                "none".to_string()
            } else {
                s.trim().chars().take(24).collect()
            }
        };
        vec![
            (
                "remove um/uh",
                if p.fillers { "on" } else { "off" }.to_string(),
            ),
            ("AI rewrite", polish::backend_label(&p.backend).to_string()),
            ("clean", clean_label(p.clean).to_string()),
            (
                "model",
                if p.backend.is_empty() {
                    "-".into()
                } else {
                    polish::model_for(&self.cfg, &p.backend)
                },
            ),
            (
                "style",
                if p.style.is_empty() {
                    "clean".to_string()
                } else {
                    p.style.clone()
                },
            ),
            ("instructions", cut(&p.instructions)),
            (
                "server URL",
                if p.base_url.is_empty() {
                    "localhost:1234/v1".into()
                } else {
                    p.base_url.clone()
                },
            ),
            ("dictionary", count(p.dictionary.len(), "word", "words")),
            (
                "replacements",
                count(p.replacements.len(), "phrase", "phrases"),
            ),
            ("styles per app", count(p.apps.len(), "app", "apps")),
        ]
    }

    pub fn polish_hint(&self) -> &'static str {
        if let Some(input) = &self.polish_ui.input {
            return match input.what {
                InputFor::Word(_) => "a name or term, spelled as it should be written",
                InputFor::Say(_) => "the words you will say; case and punctuation don't matter",
                InputFor::Text { .. } => "exactly what they become; \\n starts a new line",
                InputFor::App => "an open app's name or a bundle id; tab completes",
                InputFor::Instructions(_) => {
                    "followed in this app, after the instructions for everything"
                }
                InputFor::Import if input.kind == ListKind::Apps => {
                    "a file exported from here; rules for apps already listed are kept"
                }
                InputFor::Import => {
                    "a text file, one entry per line; entries already here are kept"
                }
                InputFor::Export => "a file to write; it is replaced if it is there",
            };
        }
        if self.polish_ui.list_focus {
            return match self.polish_list() {
                Some(ListKind::Apps) => "← → its style, t its language, enter its instructions; i and x use ~/wrat-app-styles.json",
                Some(ListKind::Replacements) => "said anywhere in a take, a phrase becomes its text; i and x use ~/wrat-replacements.txt",
                _ => "spelled exactly in every take, and a hint to the speech model; i and x use ~/wrat-dictionary.txt",
            };
        }
        match self.polish_ui.sel {
            0 => "strips filler sounds on your machine, no model involved",
            1 => "on-device stays on your machine; cloud sends the text to that provider",
            2 => self.clean_hint(),
            3 => "← → browses what the backend offers, enter types a name",
            4 => "how the rewrite should sound",
            5 => "enter to type: anything you'd tell an editor, e.g. 'British spelling'",
            6 => "for LM Studio, llama-server or any OpenAI-compatible server (AI rewrite: custom)",
            7 => "names and terms spelled exactly; the speech model hears them as hints. enter edits the list",
            8 => "say a phrase, get its text word for word. enter edits the list",
            _ => "a style, language and instructions for each app you dictate into. enter edits the list",
        }
    }

    /// What the clean row's setting does, as set now.
    fn clean_hint(&self) -> &'static str {
        if self.cfg.polish.backend.is_empty() {
            return "which takes the AI rewrite cleans up; needs an AI rewrite (the row above)";
        }
        match self.cfg.polish.clean {
            CleanMode::Always => "every take is cleaned up",
            CleanMode::Key => {
                "only takes you press c during are cleaned up; the others are pasted as said"
            }
            CleanMode::Off => "takes are pasted as said",
        }
    }

    fn polish_cycle(&mut self, dir: i32) {
        let bump = |items: &[String], cur: &str| -> Option<String> {
            if items.is_empty() {
                return None;
            }
            let n = items.len() as i32;
            let i = items
                .iter()
                .position(|c| c == cur)
                .map(|i| i as i32)
                .unwrap_or(-1);
            Some(items[(i + dir).rem_euclid(n) as usize].clone())
        };
        match self.polish_ui.sel {
            0 => self.cfg.polish.fillers = !self.cfg.polish.fillers,
            1 => {
                let items: Vec<String> = polish::BACKENDS.iter().map(|b| b.to_string()).collect();
                if let Some(b) = bump(&items, &self.cfg.polish.backend) {
                    self.cfg.polish.backend = b;
                }
                self.refresh_polish_models();
            }
            2 => self.cfg.polish.clean = step_clean(self.cfg.polish.clean, dir),
            3 => {
                let backend = self.cfg.polish.backend.clone();
                let cur = polish::model_for(&self.cfg, &backend);
                let items = self
                    .polish_ui
                    .models
                    .lock()
                    .map(|m| m.clone())
                    .unwrap_or_default();
                if let Some(m) = bump(&items, &cur) {
                    self.cfg.polish.models.insert(backend, m);
                }
            }
            4 => {
                let items: Vec<String> =
                    polish::STYLES.iter().map(|(n, ..)| n.to_string()).collect();
                let cur = if self.cfg.polish.style.is_empty() {
                    "clean".to_string()
                } else {
                    self.cfg.polish.style.clone()
                };
                if let Some(s) = bump(&items, &cur) {
                    self.cfg.polish.style = s;
                }
            }
            // The three lists have no value to step through: → walks in.
            7..=9 if dir > 0 => return self.polish_apply(),
            _ => return,
        }
        self.cfg.save();
    }

    /// Enter / click on the selected row.
    pub(crate) fn polish_apply(&mut self) {
        match self.polish_ui.sel {
            3 if !self.cfg.polish.backend.is_empty() => {
                self.key_input = polish::model_for(&self.cfg, &self.cfg.polish.backend);
                self.polish_ui.typing = Some(0);
            }
            5 => {
                self.key_input = self.cfg.polish.instructions.clone();
                self.polish_ui.typing = Some(1);
            }
            6 => {
                self.key_input = self.cfg.polish.base_url.clone();
                self.polish_ui.typing = Some(2);
            }
            7..=9 => {
                self.polish_ui.list_focus = true;
                if self.polish_list() == Some(ListKind::Apps) {
                    self.fetch_running_apps();
                }
            }
            _ => self.polish_cycle(1),
        }
    }

    fn polish_try(&mut self) {
        let setup = polish::Setup::from_cfg(&self.cfg, None);
        let slot = self.polish_ui.trial.clone();
        if let Ok(mut s) = slot.lock() {
            *s = None;
        }
        self.polish_ui.trying = true;
        std::thread::spawn(move || {
            let (text, note) = polish::run(TRIAL_TEXT, &setup);
            if let Ok(mut s) = slot.lock() {
                *s = Some(match note {
                    Some(n) => Err(n),
                    None => Ok(text),
                });
            }
        });
    }

    pub(crate) fn key_polish(&mut self, code: KeyCode) {
        self.polish_ui.note = None;
        if self.polish_ui.input.is_some() {
            return self.key_list_input(code);
        }
        if self.polish_ui.list_focus {
            return self.key_list(code);
        }
        if let Some(field) = self.polish_ui.typing {
            match code {
                KeyCode::Esc => {
                    self.key_input.clear();
                    self.polish_ui.typing = None;
                }
                KeyCode::Backspace => {
                    self.key_input.pop();
                }
                KeyCode::Enter => {
                    let text = self.key_input.trim().to_string();
                    self.key_input.clear();
                    self.polish_ui.typing = None;
                    match field {
                        0 => {
                            let backend = self.cfg.polish.backend.clone();
                            self.cfg.polish.models.insert(backend, text);
                        }
                        1 => self.cfg.polish.instructions = text,
                        _ => {
                            self.cfg.polish.base_url = text;
                            self.refresh_polish_models();
                        }
                    }
                    self.cfg.save();
                }
                KeyCode::Char(c) => self.key_input.push(c),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.polish_ui.sel = self.polish_ui.sel.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.polish_ui.sel = (self.polish_ui.sel + 1).min(POLISH_ROWS - 1)
            }
            KeyCode::Left | KeyCode::Char('h') => self.polish_cycle(-1),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => self.polish_cycle(1),
            KeyCode::Enter => self.polish_apply(),
            KeyCode::Char('t') => self.polish_try(),
            KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Settings,
            _ => {}
        }
    }

    /// Keys while a list has the focus.
    fn key_list(&mut self, code: KeyCode) {
        let Some(kind) = self.polish_list() else {
            self.polish_ui.list_focus = false;
            return;
        };
        let k = kind.index();
        let len = self.list_len(kind);
        let sel = self.polish_ui.list_sel[k].min(len.saturating_sub(1));
        self.polish_ui.list_sel[k] = sel;
        let open = |what: InputFor, text: String| Some(ListInput { kind, what, text });
        match code {
            KeyCode::Esc | KeyCode::Char('q') => self.polish_ui.list_focus = false,
            KeyCode::Up | KeyCode::Char('k') => self.polish_ui.list_sel[k] = sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.polish_ui.list_sel[k] = (sel + 1).min(len.saturating_sub(1))
            }
            KeyCode::Home | KeyCode::Char('g') => self.polish_ui.list_sel[k] = 0,
            KeyCode::End | KeyCode::Char('G') => self.polish_ui.list_sel[k] = len.saturating_sub(1),
            KeyCode::Char('a') => {
                self.polish_ui.input = match kind {
                    ListKind::Words => open(InputFor::Word(None), String::new()),
                    ListKind::Replacements => open(InputFor::Say(None), String::new()),
                    ListKind::Apps => {
                        self.fetch_running_apps();
                        open(InputFor::App, String::new())
                    }
                };
            }
            KeyCode::Enter | KeyCode::Char('e') if len > 0 => {
                let p = &self.cfg.polish;
                self.polish_ui.input = match kind {
                    ListKind::Words => open(InputFor::Word(Some(sel)), p.dictionary[sel].clone()),
                    ListKind::Replacements => {
                        open(InputFor::Say(Some(sel)), p.replacements[sel].say.clone())
                    }
                    ListKind::Apps => open(
                        InputFor::Instructions(sel),
                        p.apps[sel].instructions.clone(),
                    ),
                };
            }
            KeyCode::Char('d') | KeyCode::Delete | KeyCode::Backspace if len > 0 => {
                let p = &mut self.cfg.polish;
                let gone = match kind {
                    ListKind::Words => p.dictionary.remove(sel),
                    ListKind::Replacements => p.replacements.remove(sel).say,
                    ListKind::Apps => {
                        let r = p.apps.remove(sel);
                        if r.name.is_empty() {
                            r.app
                        } else {
                            r.name
                        }
                    }
                };
                self.polish_ui.list_sel[k] = sel.min(len.saturating_sub(2));
                self.cfg.save();
                self.polish_ui.note = Some(format!("removed {gone}"));
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Right | KeyCode::Char('l')
                if kind == ListKind::Apps && len > 0 =>
            {
                let dir = if matches!(code, KeyCode::Left | KeyCode::Char('h')) {
                    -1
                } else {
                    1
                };
                let mut styles = vec![""];
                styles.extend(polish::STYLES.iter().map(|(n, ..)| *n));
                let rule = &mut self.cfg.polish.apps[sel];
                let i = styles.iter().position(|s| *s == rule.style).unwrap_or(0) as i32;
                rule.style = styles[(i + dir).rem_euclid(styles.len() as i32) as usize].to_string();
                self.cfg.save();
            }
            KeyCode::Char('t') if kind == ListKind::Apps && len > 0 => {
                let mut langs = vec!["", "off"];
                langs.extend(polish::TRANSLATE);
                let rule = &mut self.cfg.polish.apps[sel];
                let i = langs.iter().position(|l| *l == rule.translate).unwrap_or(0);
                rule.translate = langs[(i + 1) % langs.len()].to_string();
                self.cfg.save();
            }
            KeyCode::Char('i') => {
                self.polish_ui.input = open(InputFor::Import, kind.default_file().to_string())
            }
            KeyCode::Char('x') => {
                self.polish_ui.input = open(InputFor::Export, kind.default_file().to_string())
            }
            _ => {}
        }
    }

    /// Keys while the input line under a list is open.
    fn key_list_input(&mut self, code: KeyCode) {
        let typed = match &self.polish_ui.input {
            Some(input) => input.text.clone(),
            None => return,
        };
        let suggestion = self.app_suggestion(&typed, 0);
        let Some(input) = self.polish_ui.input.as_mut() else {
            return;
        };
        match code {
            KeyCode::Esc => self.polish_ui.input = None,
            KeyCode::Backspace => {
                input.text.pop();
            }
            KeyCode::Char(c) => input.text.push(c),
            KeyCode::Tab if input.what == InputFor::App => {
                if let Some((name, _)) = suggestion {
                    input.text = name;
                }
            }
            KeyCode::Enter => {
                if let Some(input) = self.polish_ui.input.take() {
                    self.commit_list_input(input);
                }
            }
            _ => {}
        }
    }

    /// The input line's enter: add, change, import or export.
    pub(crate) fn commit_list_input(&mut self, input: ListInput) {
        let ListInput { kind, what, text } = input;
        let k = kind.index();
        let trimmed = text.trim().to_string();
        let p = &mut self.cfg.polish;
        let status = match what {
            _ if trimmed.is_empty() && !matches!(what, InputFor::Instructions(_)) => return,
            InputFor::Word(at) => {
                // Edited in place: out with the old, the new one checked
                // against the rest, then put back where the old one was.
                let old = at.map(|i| p.dictionary.remove(i));
                if polish::add_word(&mut p.dictionary, &trimmed) {
                    let added = p.dictionary.pop().unwrap_or_default();
                    let i = at.unwrap_or(p.dictionary.len()).min(p.dictionary.len());
                    p.dictionary.insert(i, added);
                    self.polish_ui.list_sel[k] = i;
                    format!(
                        "{} {trimmed}",
                        if old.is_some() { "changed to" } else { "added" }
                    )
                } else {
                    if let (Some(i), Some(old)) = (at, old) {
                        p.dictionary.insert(i, old);
                    }
                    format!("{trimmed} is in the dictionary already")
                }
            }
            InputFor::Say(at) => {
                // On to the text, with what it says now when editing.
                let current = at
                    .and_then(|i| p.replacements.get(i))
                    .map(|r| r.text.replace('\n', "\\n"))
                    .unwrap_or_default();
                self.polish_ui.input = Some(ListInput {
                    kind,
                    what: InputFor::Text { say: trimmed, at },
                    text: current,
                });
                return;
            }
            InputFor::Text { say, at } => {
                let text = text.trim().replace("\\n", "\n");
                if let Some(i) = at {
                    // A renamed phrase leaves its old entry behind.
                    if polish::find_replacement(&p.replacements, &say) != Some(i)
                        && i < p.replacements.len()
                    {
                        p.replacements.remove(i);
                    }
                }
                let new = polish::set_replacement(&mut p.replacements, &say, &text);
                self.polish_ui.list_sel[k] =
                    polish::find_replacement(&p.replacements, &say).unwrap_or(0);
                if new {
                    format!("\"{say}\" added")
                } else {
                    format!("\"{say}\" changed")
                }
            }
            InputFor::App => {
                let found = self.app_suggestion(&trimmed, 0).filter(|(name, id)| {
                    name.eq_ignore_ascii_case(&trimmed) || id.eq_ignore_ascii_case(&trimmed)
                });
                let (name, id) = match found {
                    Some(pair) => pair,
                    None => (
                        trimmed.rsplit('.').next().unwrap_or(&trimmed).to_string(),
                        trimmed.clone(),
                    ),
                };
                let p = &mut self.cfg.polish;
                if polish::add_app_rule(&mut p.apps, &id, &name) {
                    self.polish_ui.list_sel[k] = p.apps.len() - 1;
                    format!("{name} added, ← → picks its style")
                } else {
                    format!("{name} has a rule already")
                }
            }
            InputFor::Instructions(i) => match p.apps.get_mut(i) {
                Some(rule) => {
                    rule.instructions = trimmed;
                    format!(
                        "instructions for {} saved",
                        if rule.name.is_empty() {
                            &rule.app
                        } else {
                            &rule.name
                        }
                    )
                }
                None => return,
            },
            InputFor::Import => {
                let path = expand_home(&trimmed);
                match std::fs::read_to_string(&path) {
                    Err(e) => format!("could not read {trimmed}: {e}"),
                    Ok(body) => {
                        let n = match kind {
                            ListKind::Words => polish::import_words(&mut p.dictionary, &body),
                            ListKind::Replacements => {
                                polish::import_replacements(&mut p.replacements, &body)
                            }
                            ListKind::Apps => match serde_json::from_str::<Vec<AppStyle>>(&body) {
                                Ok(rules) => rules
                                    .into_iter()
                                    .filter(|r| {
                                        let fresh =
                                            polish::add_app_rule(&mut p.apps, &r.app, &r.name);
                                        if fresh {
                                            if let Some(last) = p.apps.last_mut() {
                                                *last = r.clone();
                                            }
                                        }
                                        fresh
                                    })
                                    .count(),
                                Err(e) => {
                                    self.polish_ui.note =
                                        Some(format!("{trimmed} is not a list of app styles: {e}"));
                                    return;
                                }
                            },
                        };
                        format!("imported {n} new from {trimmed}")
                    }
                }
            }
            InputFor::Export => {
                let body = match kind {
                    ListKind::Words => polish::export_words(&p.dictionary),
                    ListKind::Replacements => polish::export_replacements(&p.replacements),
                    ListKind::Apps => {
                        serde_json::to_string_pretty(&p.apps).unwrap_or_default() + "\n"
                    }
                };
                let n = self.list_len(kind);
                match std::fs::write(expand_home(&trimmed), body) {
                    Ok(()) => format!("exported {n} to {trimmed}"),
                    Err(e) => format!("could not write {trimmed}: {e}"),
                }
            }
        };
        self.cfg.save();
        self.polish_ui.note = Some(status);
    }
}
