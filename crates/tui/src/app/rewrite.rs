//! `r` in the history: the selected take in another style, or changed as you
//! say in a line. The words as they were said stay with it.

use super::*;
use wrat_core::polish::{How, STYLE_LABELS};

#[derive(Default)]
pub struct RewriteUi {
    /// The list is open, on this row: the styles, then an instruction.
    pub pick: Option<usize>,
    /// The instruction being typed.
    pub typing: Option<String>,
    running: Option<Running>,
}

struct Running {
    entry: history::Entry,
    done: Receiver<Result<String, String>>,
}

impl App {
    pub(super) fn open_rewrite(&mut self) {
        if self.rewrite.running.is_some() || self.history_selected().is_none() {
            return;
        }
        if self.cfg.polish.backend.is_empty() {
            self.history_note = Some("needs an AI backend, pick one in clean-up settings".into());
            return;
        }
        self.rewrite.pick = Some(0);
    }

    pub fn rewriting(&self) -> bool {
        self.rewrite.running.is_some()
    }

    /// True when the key was for the list or the field.
    pub(super) fn key_rewrite(&mut self, code: KeyCode) -> bool {
        if let Some(text) = &mut self.rewrite.typing {
            match code {
                KeyCode::Esc => self.rewrite.typing = None,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) => text.push(c),
                KeyCode::Enter => {
                    let text = std::mem::take(text).trim().to_string();
                    self.rewrite.typing = None;
                    if !text.is_empty() {
                        self.start_rewrite(None, text);
                    }
                }
                _ => {}
            }
            return true;
        }
        let Some(at) = self.rewrite.pick else {
            return false;
        };
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.rewrite.pick = Some(at.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => {
                self.rewrite.pick = Some((at + 1).min(STYLE_LABELS.len()))
            }
            KeyCode::Enter => {
                self.rewrite.pick = None;
                match STYLE_LABELS.get(at) {
                    Some(style) => self.start_rewrite(Some(style.id), String::new()),
                    None => self.rewrite.typing = Some(String::new()),
                }
            }
            _ => self.rewrite.pick = None,
        }
        true
    }

    fn start_rewrite(&mut self, style: Option<&'static str>, instruction: String) {
        let Some((_, entry)) = self.history_selected() else {
            return;
        };
        let (entry, cfg) = (entry.clone(), self.cfg.clone());
        let (tx, done) = mpsc::channel();
        self.history_note = None;
        self.rewrite.running = Some(Running {
            entry: entry.clone(),
            done,
        });
        std::thread::spawn(move || {
            let how = match style {
                Some(id) => How::Style(id),
                None => How::Instruction(&instruction),
            };
            let _ = tx.send(wrat_core::polish::again(&entry, how, &cfg));
        });
    }

    pub(super) fn tick_rewrite(&mut self) {
        let Some(running) = &self.rewrite.running else {
            return;
        };
        let result = match running.done.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("it stopped unexpectedly".into()),
        };
        let Some(Running { entry, .. }) = self.rewrite.running.take() else {
            return;
        };
        self.history_note = Some(match result {
            Ok(text) => {
                self.change_entry(&entry, entry.rewritten(text));
                "rewritten, u puts the text back".into()
            }
            Err(e) => format!("not rewritten: {e}"),
        });
    }

    /// `u`: the text from before the rewrite. On one that was not rewritten,
    /// the words as they were said.
    pub(super) fn undo_rewrite(&mut self) {
        let Some((_, entry)) = self.history_selected() else {
            return;
        };
        let entry = entry.clone();
        let (new, note) = match (entry.undone(), entry.as_said()) {
            (Some(before), _) => (before, "back to the text before"),
            (None, Some(said)) => (said, "the words as they were said"),
            _ => return,
        };
        self.change_entry(&entry, new);
        self.history_note = Some(note.into());
    }

    fn change_entry(&mut self, old: &history::Entry, new: history::Entry) {
        history::replace(old, &new);
        let sel = self.history_sel;
        self.set_history(history::load());
        self.history_sel = sel.min(self.history_view.len().saturating_sub(1));
    }
}
