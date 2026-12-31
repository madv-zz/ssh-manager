//! The one question before something kept is removed (`docs/ui.md`).

use egui::{Key, Modifiers, Ui};

use crate::lang::{Texts, fill};
use crate::window::dialog;

/// What was asked to be removed and not yet answered: which, and its name.
pub(crate) struct Removal<K>(Option<(K, String)>);

impl<K> Default for Removal<K> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: Copy> Removal<K> {
    pub(crate) fn ask(&mut self, which: K, name: impl Into<String>) {
        self.0 = Some((which, name.into()));
    }

    /// Show the question, if there is one. After a yes: which, and the name it
    /// had, to check that it is still the same one.
    pub(crate) fn confirm(&mut self, ui: &Ui, texts: &Texts) -> Option<(K, String)> {
        let (_, name) = self.0.as_ref()?;
        let mut answer = ui
            .input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            .then_some(false);
        dialog(ui, texts.delete, |ui| {
            ui.label(fill(texts.delete_ask, &[name]));
            ui.horizontal(|ui| {
                // Cancel first, and nothing agrees on Enter.
                if ui.button(texts.cancel).clicked() {
                    answer = Some(false);
                }
                if ui.button(texts.really_delete).clicked() {
                    answer = Some(true);
                }
            });
        });
        let yes = answer?;
        self.0.take().filter(|_| yes)
    }
}
