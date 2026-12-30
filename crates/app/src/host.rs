//! The real windows: the main one and the tool windows of [`Desk`], all drawn
//! by the processor.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, Event, FullOutput, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use egui_winit::ActionRequested;
use softbuffer::{SoftBufferError, Surface};
use ssh_manager::detach::Desk;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle};
#[cfg(target_os = "linux")]
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId};

pub type Draw = Box<dyn FnMut(&mut Ui)>;

/// The most often a minimized program draws.
const HIDDEN_PACE: Duration = Duration::from_millis(100);

/// The widest picture egui may ask for. Without it egui assumes 2048, which
/// makes remote screens smaller than they can be shown.
const MAX_PICTURE_SIDE: usize = 4096;

/// Something wants a new frame at this time.
struct Wake(Instant);

/// The order of the fields is the order they are dropped in: the clipboard in
/// `state` needs the window and the display until it is gone (Wayland).
struct Pane {
    state: egui_winit::State,
    surface: Surface<OwnedDisplayHandle, Rc<Window>>,
    window: Rc<Window>,
    renderer: EguiSoftwareRender,
}

impl Pane {
    fn open(
        event_loop: &ActiveEventLoop,
        display: &softbuffer::Context<OwnedDisplayHandle>,
        context: &Context,
        title: &str,
        size: Vec2,
    ) -> Result<Self, String> {
        let builder = ViewportBuilder::default()
            .with_title(title)
            .with_app_id("ssh-manager")
            .with_inner_size(size);
        let window = egui_winit::create_window(context, event_loop, &builder)
            .map_err(|error| error.to_string())?;
        let window = Rc::new(window);
        let surface = Surface::new(display, window.clone()).map_err(|error| error.to_string())?;
        #[allow(clippy::cast_possible_truncation, reason = "a screen scale")]
        let scale = window.scale_factor() as f32;
        let state = egui_winit::State::new(
            context.clone(),
            ViewportId::ROOT,
            &window,
            Some(scale),
            // Without it the system theme is only known after it changes.
            window.theme(),
            Some(MAX_PICTURE_SIDE),
        );
        Ok(Self {
            state,
            surface,
            window,
            renderer: EguiSoftwareRender::new(ColorFieldOrder::Bgra),
        })
    }

    /// Do what the frame asked of this window. Returns true when it asked to
    /// be closed.
    fn obey(&mut self, context: &Context, output: &mut FullOutput) -> bool {
        let Some(root) = output.viewport_output.remove(&ViewportId::ROOT) else {
            return false;
        };
        let close = root.commands.contains(&ViewportCommand::Close);
        let mut info = egui::ViewportInfo::default();
        let mut actions = Vec::new();
        egui_winit::process_viewport_commands(
            context,
            &mut info,
            root.commands,
            &self.window,
            &mut actions,
        );
        // Cut, copy and paste by the mouse or a menu are left to the window loop.
        for action in actions {
            let event = match action {
                ActionRequested::Cut => Event::Cut,
                ActionRequested::Copy => Event::Copy,
                ActionRequested::Paste => match self.state.clipboard_text() {
                    Some(text) if !text.is_empty() => Event::Paste(text.replace("\r\n", "\n")),
                    _ => continue,
                },
                ActionRequested::Screenshot(_) => continue,
            };
            self.state.egui_input_mut().events.push(event);
            self.window.request_redraw();
        }
        close
    }

    fn paint(&mut self, context: &Context, output: FullOutput) -> Result<(), SoftBufferError> {
        self.state
            .handle_platform_output(&self.window, output.platform_output);
        let size = self.window.inner_size();
        let width = NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN);
        let height = NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN);
        self.surface.resize(width, height)?;
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        let mut buffer = self.surface.buffer_mut()?;
        buffer.fill(0);
        let target = &mut BufferMutRef::new(
            bytemuck::cast_slice_mut(&mut buffer),
            width.get() as usize,
            height.get() as usize,
        );
        self.renderer.render(
            target,
            &primitives,
            &output.textures_delta,
            output.pixels_per_point,
        );
        buffer.present()
    }
}

#[cfg(target_os = "linux")]
fn surface_of(window: &Window) -> Option<usize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Wayland(handle) => Some(handle.surface.as_ptr() as usize),
        _ => None,
    }
}

struct Host<F> {
    make: Option<F>,
    draw: Option<Draw>,
    context: Context,
    desk: Desk,
    /// Files dropped on a window under Wayland.
    #[cfg(target_os = "linux")]
    drops: Option<waydrop::DropTarget>,
    display: softbuffer::Context<OwnedDisplayHandle>,
    title: &'static str,
    size: Vec2,
    main: Option<Pane>,
    tools: HashMap<String, Pane>,
    /// A minimized window gets no request to draw, so it is drawn directly.
    hidden_frame: Option<Instant>,
    /// When the next frame is wanted without input.
    next: Option<Instant>,
    failed: Option<String>,
}

/// Open the main window and run until it closes. `make` is called once the
/// window exists and returns what draws it.
pub fn run<F: FnOnce(Context) -> Draw>(
    title: &'static str,
    size: Vec2,
    make: F,
) -> Result<(), String> {
    let event_loop = EventLoop::<Wake>::with_user_event()
        .build()
        .map_err(|error| error.to_string())?;
    let display = softbuffer::Context::new(event_loop.owned_display_handle())
        .map_err(|error| error.to_string())?;
    let context = Context::default();
    // Tool windows are windows of their own, not egui viewports.
    context.set_embed_viewports(true);
    // Ctrl+Q belongs to the terminal (XON); closing is done with the window.
    context.options_mut(|options| options.quit_shortcuts.clear());
    let proxy = event_loop.create_proxy();
    let wake: Arc<dyn Fn(&Context) + Send + Sync> = Arc::new(move |context: &Context| {
        let proxy = proxy.clone();
        context.set_request_repaint_callback(move |info| {
            // A wait too long to add up is no wait at all.
            if let Some(when) = Instant::now().checked_add(info.delay) {
                proxy.send_event(Wake(when)).ok();
            }
        });
    });
    wake(&context);
    let desk = Desk::default();
    desk.lock().prepare = Some(wake);
    desk.install(&context);
    #[cfg(target_os = "linux")]
    let drops = {
        let proxy = event_loop.create_proxy();
        waydrop::DropTarget::new(event_loop.owned_display_handle(), move || {
            proxy.send_event(Wake(Instant::now())).ok();
        })
    };
    let mut host = Host {
        #[cfg(target_os = "linux")]
        drops,
        make: Some(make),
        draw: None,
        context,
        desk,
        display,
        title,
        size,
        main: None,
        tools: HashMap::new(),
        hidden_frame: None,
        next: None,
        failed: None,
    };
    event_loop
        .run_app(&mut host)
        .map_err(|error| error.to_string())?;
    host.failed.map_or(Ok(()), Err)
}

impl<F: FnOnce(Context) -> Draw> Host<F> {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: String) {
        self.failed = Some(error);
        event_loop.exit();
    }

    fn redraw(&self) {
        if let Some(main) = &self.main {
            main.window.request_redraw();
        }
    }

    fn hidden(&self) -> bool {
        self.main.as_ref().is_some_and(|main| {
            main.window.is_minimized() == Some(true) || main.window.is_visible() == Some(false)
        })
    }

    /// Give dropped files to the window they were dropped on, as egui expects
    /// them.
    #[cfg(target_os = "linux")]
    fn take_drops(&mut self) {
        let Some(drops) = &mut self.drops else {
            return;
        };
        for dropped in drops.poll() {
            let Some(pane) = self
                .main
                .iter_mut()
                .chain(self.tools.values_mut())
                .find(|pane| surface_of(&pane.window) == Some(dropped.surface))
            else {
                continue;
            };
            let files = dropped.paths.into_iter().map(|path| egui::DroppedFile {
                path: Some(path),
                ..Default::default()
            });
            pane.state.egui_input_mut().dropped_files.extend(files);
            self.next = Some(Instant::now());
        }
    }

    fn at(&mut self, when: Instant) {
        self.next = Some(self.next.map_or(when, |next| next.min(when)));
    }

    /// One frame of everything. The main window draws the tool windows too.
    fn frame(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let (Some(main), Some(draw)) = (&mut self.main, &mut self.draw) else {
            return Ok(());
        };
        {
            let mut windows = self.desk.lock();
            for (key, child) in &mut windows.children {
                child.shown = false;
                if let Some(pane) = self.tools.get_mut(key) {
                    let input = pane.state.take_egui_input(&pane.window);
                    child.input = input;
                }
            }
        }
        let input = main.state.take_egui_input(&main.window);
        let mut output = self.context.run_ui(input, |ui| draw(ui));
        if main.obey(&self.context, &mut output) {
            event_loop.exit();
        }
        main.paint(&self.context, output)
            .map_err(|error| error.to_string())?;

        let mut windows = self.desk.lock();
        windows.children.retain(|_, child| child.shown);
        self.tools
            .retain(|key, _| windows.children.contains_key(key));
        for (key, child) in &mut windows.children {
            let Some(mut output) = child.output.take() else {
                continue;
            };
            // Copied text belongs to the main window: the clipboard of a tool
            // window ends with it (Wayland).
            output.platform_output.commands.retain(|command| {
                let egui::OutputCommand::CopyText(text) = command else {
                    return true;
                };
                main.state.set_clipboard_text(text.clone());
                false
            });
            // A tool window that fails is closed; the sessions go on.
            if !self.tools.contains_key(key) {
                match Pane::open(
                    event_loop,
                    &self.display,
                    &child.context,
                    &child.title,
                    child.size,
                ) {
                    Ok(pane) => {
                        // The first picture was drawn before the window existed.
                        pane.window.request_redraw();
                        main.window.request_redraw();
                        self.tools.insert(key.clone(), pane);
                    }
                    Err(error) => {
                        eprintln!("cannot open a window: {error}");
                        child.close = true;
                        main.window.request_redraw();
                    }
                }
            }
            if let Some(pane) = self.tools.get_mut(key) {
                pane.window.set_title(&child.title);
                if pane.obey(&child.context, &mut output) {
                    child.close = true;
                    main.window.request_redraw();
                }
                if let Err(error) = pane.paint(&child.context, output) {
                    eprintln!("cannot draw a window: {error}");
                    child.close = true;
                    main.window.request_redraw();
                }
            }
        }
        Ok(())
    }
}

impl<F: FnOnce(Context) -> Draw> ApplicationHandler<Wake> for Host<F> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.main.is_some() {
            return;
        }
        match Pane::open(
            event_loop,
            &self.display,
            &self.context,
            self.title,
            self.size,
        ) {
            Ok(pane) => {
                pane.window.request_redraw();
                self.main = Some(pane);
                self.draw = self.make.take().map(|make| make(self.context.clone()));
            }
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, Wake(when): Wake) {
        self.at(when);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        self.take_drops();
        if self.next.is_some_and(|next| next <= Instant::now()) {
            self.next = None;
            if !self.hidden() {
                self.redraw();
            } else if let Some(wait) = self
                .hidden_frame
                .map(|last| last + HIDDEN_PACE)
                .filter(|when| *when > Instant::now())
            {
                self.next = Some(wait);
            } else {
                // Locking and the tool windows go on while minimized.
                self.hidden_frame = Some(Instant::now());
                if let Err(error) = self.frame(event_loop) {
                    self.fail(event_loop, error);
                }
            }
        }
        event_loop.set_control_flow(match self.next {
            Some(next) => ControlFlow::WaitUntil(next),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // While the event loop and its display are still there.
        #[cfg(target_os = "linux")]
        {
            self.drops = None;
        }
        self.tools.clear();
        self.main = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        #[cfg(target_os = "linux")]
        if let (WindowEvent::Focused(false), Some(drops)) = (&event, &mut self.drops) {
            drops.renew();
        }
        let is_main = self.main.as_ref().is_some_and(|m| m.window.id() == id);
        if is_main {
            match event {
                WindowEvent::CloseRequested => event_loop.exit(),
                WindowEvent::RedrawRequested => {
                    if let Err(error) = self.frame(event_loop) {
                        self.fail(event_loop, error);
                    }
                }
                event => {
                    if let Some(main) = &mut self.main
                        && main.state.on_window_event(&main.window, &event).repaint
                    {
                        main.window.request_redraw();
                    }
                }
            }
            return;
        }
        let Some((key, pane)) = self.tools.iter_mut().find(|(_, p)| p.window.id() == id) else {
            return;
        };
        let wanted = match event {
            WindowEvent::CloseRequested => {
                if let Some(child) = self.desk.lock().children.get_mut(key) {
                    child.close = true;
                }
                true
            }
            // Every window is drawn in the frame of the main one.
            WindowEvent::RedrawRequested => true,
            event => pane.state.on_window_event(&pane.window, &event).repaint,
        };
        if wanted {
            self.redraw();
            // A minimized main window does not answer that.
            if self.hidden() {
                self.at(Instant::now());
            }
        }
    }
}
