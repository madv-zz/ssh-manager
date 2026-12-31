//! Tool windows as windows of the operating system.
//!
//! Each has an egui context of its own. The program that owns the real windows
//! puts a [`Desk`] in the main context; without one, as in the tests, a tool
//! window is drawn inside the main window.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use egui::{Context, FullOutput, Id, RawInput, Theme, Ui, Vec2, Window};

/// One tool window.
pub struct Child {
    pub context: Context,
    pub title: String,
    /// Size to open with.
    pub size: Vec2,
    /// Input gathered for the next frame.
    pub input: RawInput,
    /// What the last frame drew; taken by the owner of the window.
    pub output: Option<FullOutput>,
    /// Drawn in the frame that just ran. The others are closed.
    pub shown: bool,
    /// The user asked the system to close it.
    pub close: bool,
}

/// Called with the context of a new tool window.
pub type Prepare = Arc<dyn Fn(&Context) + Send + Sync>;

#[derive(Default)]
pub struct Windows {
    pub children: BTreeMap<String, Child>,
    /// Called when a child is made, to wake the program when it wants a frame.
    pub prepare: Option<Prepare>,
}

#[derive(Clone, Default)]
pub struct Desk(Arc<Mutex<Windows>>);

impl Desk {
    pub fn lock(&self) -> MutexGuard<'_, Windows> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Put it where the tool windows look for it.
    pub fn install(&self, context: &Context) {
        context.data_mut(|data| data.insert_temp(id(), self.clone()));
    }

    /// Whether a tool window got a key or a click since the last frame.
    pub fn used(context: &Context) -> bool {
        Self::of(context).is_some_and(|desk| {
            desk.lock().children.values().any(|child| {
                child.input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::PointerButton { .. }
                            | egui::Event::MouseWheel { .. }
                            | egui::Event::Ime(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::Touch { .. }
                    )
                })
            })
        })
    }

    /// Whether tool windows are windows of their own.
    pub fn installed(context: &Context) -> bool {
        Self::of(context).is_some()
    }

    fn of(context: &Context) -> Option<Self> {
        context.data(|data| data.get_temp(id()))
    }
}

fn id() -> Id {
    Id::new("tool windows")
}

/// Draw a tool window. `window` is used when it stays inside the main window;
/// closing either kind clears `open`. Returns true when the user closed a
/// window of its own that has no `open` to clear.
pub(crate) fn show(
    ui: &Ui,
    key: &str,
    title: &str,
    size: [f32; 2],
    window: Window<'_>,
    open: Option<&mut bool>,
    contents: impl FnOnce(&mut Ui),
) -> bool {
    let parent = ui.ctx();
    let Some(desk) = Desk::of(parent) else {
        match open {
            Some(open) => window.open(open).show(parent, contents),
            None => window.show(parent, contents),
        };
        return false;
    };
    // Taken out while it runs, so that the desk is not locked meanwhile.
    let taken = desk.lock().children.remove(key);
    let mut child = taken.unwrap_or_else(|| {
        let context = Context::default();
        // The contents can be drawn only once in a frame.
        context.options_mut(|options| options.max_passes = 1.try_into().expect("one"));
        desk.install(&context);
        if let Some(prepare) = &desk.lock().prepare {
            prepare(&context);
        }
        Child {
            context,
            title: String::new(),
            size: size.into(),
            input: RawInput::default(),
            output: None,
            shown: false,
            close: false,
        }
    });
    let mut closed = false;
    if std::mem::take(&mut child.close) {
        match open {
            Some(open) => *open = false,
            None => closed = true,
        }
    } else {
        // The look of the main window.
        let context = &child.context;
        context.set_theme(parent.theme());
        context.set_zoom_factor(parent.zoom_factor());
        for theme in [Theme::Dark, Theme::Light] {
            context.set_style_of(theme, parent.style_of(theme));
        }
        title.clone_into(&mut child.title);
        let input = child.input.take();
        // Escape closes the window, unless a field or a list has it first. The
        // terminal is in the main window and never sees this.
        let idle = context.memory(|memory| memory.focused().is_none())
            && !egui::Popup::is_any_open(context);
        let mut escaped = false;
        let mut contents = Some(contents);
        let mut output = context.run_ui(input, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    if let Some(contents) = contents.take() {
                        contents(ui);
                    }
                });
            });
            // A question in the window has taken it by now.
            escaped |=
                idle && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        });
        if escaped {
            child.close = true;
            parent.request_repaint();
        }
        // A picture that was not painted yet may not be lost.
        if let Some(mut earlier) = child.output.take() {
            earlier.textures_delta.append(output.textures_delta);
            output.textures_delta = earlier.textures_delta;
        }
        child.output = Some(output);
        child.shown = true;
    }
    desk.lock().children.insert(key.to_owned(), child);
    closed
}
