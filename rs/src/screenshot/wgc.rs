//! A single warm Windows Graphics Capture session for the current HWND.
//! Uses the same Windows capture library as klmom's Session 1 backend.
use image::RgbImage;
use std::{
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
    window::Window,
};
use windows_sys::Win32::Foundation::HWND;

type Reply = mpsc::SyncSender<Result<RgbImage, String>>;
type Pending = Arc<Mutex<Option<Reply>>>;

struct FrameHandler(Pending);

impl GraphicsCaptureApiHandler for FrameHandler {
    type Flags = Pending;
    type Error = String;

    fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self(context.flags))
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let pending = self.0.lock().unwrap().take();
        if let Some(reply) = pending {
            let _ = reply.send(read_frame(frame));
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        if let Some(reply) = self.0.lock().unwrap().take() {
            let _ = reply.send(Err("window-closed".into()));
        }
        Ok(())
    }
}

fn read_frame(frame: &mut Frame) -> Result<RgbImage, String> {
    let (width, height) = (frame.width(), frame.height());
    let buffer = frame.buffer().map_err(|error| error.to_string())?;
    let mut scratch = Vec::new();
    let pixels = buffer.as_nopadding_buffer(&mut scratch);
    let rgb = pixels
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    RgbImage::from_raw(width, height, rgb).ok_or_else(|| "bad-frame".into())
}

pub(super) struct Session {
    hwnd: HWND,
    pending: Pending,
    control: Option<CaptureControl<FrameHandler, String>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            let _ = control.stop();
        }
    }
}

pub(super) fn capture(session: &mut Option<Session>, hwnd: HWND) -> Result<RgbImage, String> {
    let (send, receive) = mpsc::sync_channel(1);
    let reuse = session
        .as_ref()
        .filter(|session| session.hwnd == hwnd)
        .and_then(|session| session.control.as_ref())
        .is_some_and(|control| !control.is_finished());
    let wait = if reuse {
        *session.as_ref().unwrap().pending.lock().unwrap() = Some(send);
        Duration::from_millis(40)
    } else {
        *session = None;
        if !GraphicsCaptureApi::is_supported().unwrap_or(false) {
            return Err("wgc-unavailable".into());
        }
        let cursor = if GraphicsCaptureApi::is_cursor_settings_supported().unwrap_or(false) {
            CursorCaptureSettings::WithoutCursor
        } else {
            CursorCaptureSettings::Default
        };
        let pending = Arc::new(Mutex::new(Some(send)));
        let settings = Settings::new(
            Window::from_raw_hwnd(hwnd),
            cursor,
            DrawBorderSettings::Default,
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Rgba8,
            pending.clone(),
        );
        let control =
            FrameHandler::start_free_threaded(settings).map_err(|error| error.to_string())?;
        *session = Some(Session {
            hwnd,
            pending,
            control: Some(control),
        });
        Duration::from_millis(400)
    };
    match receive.recv_timeout(wait) {
        Ok(result) => result,
        Err(_) => {
            session.as_ref().unwrap().pending.lock().unwrap().take();
            Err("wgc-frame-timeout".into())
        }
    }
}
