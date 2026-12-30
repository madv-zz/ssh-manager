//! Files dropped on a window under Wayland (`wl_data_device`).
//!
//! winit 0.30 does not report them. This listens for them next to it, on the
//! same connection, and hands them to the window loop. Nothing is offered to
//! other programs and nothing but a dropped list of files is read.
#![cfg(target_os = "linux")]

mod uri_list;

use std::io::Read;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use wayland_backend::client::Backend;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

const FILES: &str = "text/uri-list";

/// The longest list read: thousands of names, and no way to fill the memory.
const LIMIT: u64 = 1 << 20;

/// Files dropped on the window with this `wl_surface`.
pub struct Dropped {
    /// The address of the surface, as in the raw handle of the window.
    pub surface: usize,
    pub paths: Vec<PathBuf>,
}

/// What an offer can give, told by the events about it.
#[derive(Default)]
struct Offer {
    files: bool,
    /// The compositor agreed to copy; finishing without that ends the program.
    copy: bool,
}

type OfferData = Mutex<Offer>;

fn read(offer: &WlDataOffer) -> (bool, bool) {
    offer.data::<OfferData>().map_or((false, false), |data| {
        let data = data.lock().unwrap_or_else(PoisonError::into_inner);
        (data.files, data.copy)
    })
}

/// A drop whose list is still being read.
struct Reading {
    offer: WlDataOffer,
    surface: usize,
    /// The whole list, or nothing when it could not be read.
    list: Receiver<Vec<u8>>,
}

/// What the listening thread keeps.
struct State {
    connection: Connection,
    /// The drag above one of our windows.
    over: Option<(WlDataOffer, usize)>,
    sender: Sender<Reading>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

pub struct DropTarget {
    connection: Connection,
    handle: QueueHandle<State>,
    received: Receiver<Reading>,
    reading: Vec<Reading>,
    manager: WlDataDeviceManager,
    seat: WlSeat,
    device: WlDataDevice,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Keeps the display alive. Last, so it is dropped after what uses it, and
    /// after the thread has ended.
    _display: Box<dyn HasDisplayHandle>,
}

/// The connection of the window library, to get events of our own on it.
#[allow(unsafe_code)]
fn share(display: &dyn HasDisplayHandle) -> Option<Connection> {
    let RawDisplayHandle::Wayland(handle) = display.display_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: a display handle is valid for as long as its owner lives, and
    // `DropTarget` keeps the owner until everything made from this is gone
    // and its thread has ended.
    let backend = unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) };
    Some(Connection::from_backend(backend))
}

impl DropTarget {
    /// Listen for drops. `None` when this is not Wayland or it has no drag and
    /// drop. `wake` is called when `poll` has something new.
    pub fn new(
        display: impl HasDisplayHandle + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let connection = share(&display)?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).ok()?;
        let handle = queue.handle();
        let manager: WlDataDeviceManager = globals.bind(&handle, 1..=3, ()).ok()?;
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).ok()?;
        let device = manager.get_data_device(&seat, &handle, ());
        connection.flush().ok()?;
        let (sender, received) = mpsc::channel();
        let mut state = State {
            connection: connection.clone(),
            over: None,
            sender,
            wake: Arc::new(wake),
        };
        // A thread of its own: the window library does not come round for
        // events that are not its own.
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("drops".into())
            .spawn(move || {
                // It ends when told to, or with the connection.
                while !stopped.load(Ordering::Acquire)
                    && queue.blocking_dispatch(&mut state).is_ok()
                {}
            })
            .ok()?;
        Some(Self {
            connection,
            handle,
            received,
            reading: Vec::new(),
            manager,
            seat,
            device,
            stop,
            thread: Some(thread),
            _display: Box::new(display),
        })
    }

    /// Listen anew; call it when a window loses the keyboard. The compositor
    /// tells only one listener of a program about a drag, and the clipboard of
    /// each window is one too. GNOME picks the newest, so be that.
    pub fn renew(&mut self) {
        let device = self.manager.get_data_device(&self.seat, &self.handle, ());
        release(&std::mem::replace(&mut self.device, device));
        self.connection.flush().ok();
    }

    /// What was dropped since the last call.
    pub fn poll(&mut self) -> Vec<Dropped> {
        self.reading.extend(self.received.try_iter());
        let mut dropped = Vec::new();
        self.reading.retain(|reading| {
            let list = match reading.list.try_recv() {
                Err(TryRecvError::Empty) => return true,
                list => list.unwrap_or_default(),
            };
            if reading.offer.version() >= 3 && read(&reading.offer).1 {
                reading.offer.finish();
            }
            reading.offer.destroy();
            let paths = uri_list::paths(&list);
            if !paths.is_empty() {
                let surface = reading.surface;
                dropped.push(Dropped { surface, paths });
            }
            false
        });
        self.connection.flush().ok();
        dropped
    }
}

impl Drop for DropTarget {
    fn drop(&mut self) {
        release(&self.device);
        self.stop.store(true, Ordering::Release);
        // Asks for an answer, which wakes the thread so that it sees the flag.
        self.connection.display().sync(&self.handle, ());
        self.connection.flush().ok();
        // Always waited for: it must not outlive the display.
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

fn release(device: &WlDataDevice) {
    if device.version() >= 2 {
        device.release();
    }
}

impl State {
    fn leave(&mut self) {
        if let Some((offer, _)) = self.over.take() {
            offer.destroy();
        }
    }

    /// Ask for the list and read it aside: the other program writes in its
    /// own time.
    fn take(&mut self) {
        let Some((offer, surface)) = self.over.take() else {
            return;
        };
        let pipe = read(&offer).0.then(std::io::pipe).and_then(Result::ok);
        let Some((reader, writer)) = pipe else {
            offer.destroy();
            return;
        };
        offer.receive(FILES.to_owned(), writer.as_fd());
        self.connection.flush().ok();
        drop(writer);
        let (sender, list) = mpsc::channel();
        let reading = Reading {
            offer,
            surface,
            list,
        };
        if self.sender.send(reading).is_err() {
            return;
        }
        let wake = self.wake.clone();
        // It gets the pipe and nothing of Wayland: it may outlive the display
        // when the other program never finishes writing.
        std::thread::spawn(move || {
            let mut list = Vec::new();
            let whole =
                reader.take(LIMIT + 1).read_to_end(&mut list).is_ok() && list.len() as u64 <= LIMIT;
            // Half a list is not sent on.
            if !whole {
                list.clear();
            }
            if sender.send(list).is_ok() {
                wake();
            }
        });
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Enter {
                serial,
                surface,
                id,
                ..
            } => {
                state.leave();
                let Some(offer) = id else {
                    return;
                };
                let files = read(&offer).0;
                offer.accept(serial, files.then(|| FILES.to_owned()));
                if files && offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                // Only the address, to tell which of our windows it is.
                state.over = Some((offer, surface.id().as_ptr() as usize));
            }
            wl_data_device::Event::Leave => state.leave(),
            wl_data_device::Event::Drop => state.take(),
            // The clipboard is not ours; its offer is given back.
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    wayland_client::event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, OfferData::default()),
    ]);
}

impl Dispatch<WlDataOffer, OfferData> for State {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        data: &OfferData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut data = data.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            wl_data_offer::Event::Offer { mime_type } => data.files |= mime_type == FILES,
            wl_data_offer::Event::Action {
                dnd_action: WEnum::Value(action),
            } => data.copy = action == DndAction::Copy,
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: <WlDataDeviceManager as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlCallback, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
