//! The clean-up screen: AI backend, style, instructions, dictionary.

use super::*;
use crate::polish;

pub const POLISH_ROWS: usize = 9;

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
}

/// The sentence "try it" cleans up, showing off what a rewrite does.
const TRIAL_TEXT: &str = "um so the the meeting is on tuesday at two actually no at three and \
we need to uh bring first the slides second the budget and third the the contract comma ok";

pub fn polish_trial_text() -> &'static str {
    TRIAL_TEXT
}

impl App {
    pub(crate) fn open_polish(&mut self) {
        self.return_to = Screen::Settings;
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
        if self.screen != Screen::Polish || backend.is_empty() || self.cfg.polish.models.contains_key(backend) {
            return;
        }
        let models = self.polish_ui.models.lock().map(|m| m.clone()).unwrap_or_default();
        if let Some(model) = polish::pick_quick(&models) {
            self.cfg.polish.models.insert(backend.clone(), model);
            self.cfg.save();
        }
    }

    pub fn polish_rows(&self) -> Vec<(&'static str, String)> {
        let p = &self.cfg.polish;
        let cut = |s: &str| if s.trim().is_empty() { "none".to_string() } else { s.trim().chars().take(24).collect() };
        vec![
            ("remove um/uh", if p.fillers { "on" } else { "off" }.to_string()),
            ("AI rewrite", polish::backend_label(&p.backend).to_string()),
            ("model", if p.backend.is_empty() { "-".into() } else { polish::model_for(&self.cfg, &p.backend) }),
            ("style", if p.style.is_empty() { "clean".to_string() } else { p.style.clone() }),
            ("instructions", cut(&p.instructions)),
            ("server URL", if p.base_url.is_empty() { "localhost:1234/v1".into() } else { p.base_url.clone() }),
            ("dictionary", "open file".to_string()),
            ("snippets", "open file".to_string()),
            ("styles per app", "open file".to_string()),
        ]
    }

    pub fn polish_hint(&self) -> &'static str {
        match self.polish_ui.sel {
            0 => "strips filler sounds on your machine, no model involved",
            1 => "on-device stays on your machine; cloud sends the text to that provider",
            2 => "← → browses what the backend offers, enter types a name",
            3 => "how the rewrite should sound",
            4 => "enter to type: anything you'd tell an editor, e.g. 'British spelling'",
            5 => "for LM Studio, llama-server or any OpenAI-compatible server (AI rewrite: custom)",
            6 => "words for the speech model, and 'heard -> written' fixes",
            7 => "say a cue, get saved text word for word",
            _ => "pick a style automatically from the app you're dictating into",
        }
    }

    fn polish_cycle(&mut self, dir: i32) {
        let bump = |items: &[String], cur: &str| -> Option<String> {
            if items.is_empty() {
                return None;
            }
            let n = items.len() as i32;
            let i = items.iter().position(|c| c == cur).map(|i| i as i32).unwrap_or(-1);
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
            2 => {
                let backend = self.cfg.polish.backend.clone();
                let cur = polish::model_for(&self.cfg, &backend);
                let items = self.polish_ui.models.lock().map(|m| m.clone()).unwrap_or_default();
                if let Some(m) = bump(&items, &cur) {
                    self.cfg.polish.models.insert(backend, m);
                }
            }
            3 => {
                let items: Vec<String> = polish::STYLES.iter().map(|(n, ..)| n.to_string()).collect();
                let cur = if self.cfg.polish.style.is_empty() { "clean".to_string() } else { self.cfg.polish.style.clone() };
                if let Some(s) = bump(&items, &cur) {
                    self.cfg.polish.style = s;
                }
            }
            _ => return,
        }
        self.cfg.save();
    }

    /// Enter / click on the selected row.
    pub(crate) fn polish_apply(&mut self) {
        match self.polish_ui.sel {
            2 if !self.cfg.polish.backend.is_empty() => {
                self.key_input = polish::model_for(&self.cfg, &self.cfg.polish.backend);
                self.polish_ui.typing = Some(0);
            }
            4 => {
                self.key_input = self.cfg.polish.instructions.clone();
                self.polish_ui.typing = Some(1);
            }
            5 => {
                self.key_input = self.cfg.polish.base_url.clone();
                self.polish_ui.typing = Some(2);
            }
            6 => crate::paste::open_file(&polish::dictionary_path()),
            7 => crate::paste::open_file(&polish::snippets_path()),
            8 => crate::paste::open_file(&polish::app_styles_path()),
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
            KeyCode::Up | KeyCode::Char('k') => self.polish_ui.sel = self.polish_ui.sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.polish_ui.sel = (self.polish_ui.sel + 1).min(POLISH_ROWS - 1),
            KeyCode::Left | KeyCode::Char('h') => self.polish_cycle(-1),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => self.polish_cycle(1),
            KeyCode::Enter => self.polish_apply(),
            KeyCode::Char('t') => self.polish_try(),
            KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Settings,
            _ => {}
        }
    }
}
