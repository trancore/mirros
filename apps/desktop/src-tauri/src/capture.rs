use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT},
};

use image::{ImageBuffer, Rgba, codecs::jpeg::JpegEncoder, imageops::FilterType};
use mirrors_lan::{Error, Lan};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    graphics_capture_picker::{Error as PickerError, GraphicsCapturePicker},
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
};

pub struct Control {
    thread_id: u32,
    alive: Arc<Mutex<bool>>,
}

impl Control {
    pub fn stop(self) -> Result<(), Error> {
        if *self.alive.lock().unwrap()
            && unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

type Ready = mpsc::Sender<Result<Option<Control>, Error>>;

#[derive(Clone, Copy)]
pub struct Quality {
    edge: u32,
    interval: Duration,
    jpeg: u8,
}

impl Quality {
    pub fn parse(name: &str) -> Result<Self, Error> {
        match name {
            "standard" => Ok(Self {
                edge: 1280,
                interval: Duration::from_nanos(33_333_334),
                jpeg: 72,
            }),
            "high" => Ok(Self {
                edge: 1280,
                interval: Duration::from_nanos(16_666_667),
                jpeg: 72,
            }),
            "low" => Ok(Self {
                edge: 960,
                interval: Duration::from_millis(50),
                jpeg: 65,
            }),
            _ => Err("未対応の画質設定です。".into()),
        }
    }
}

pub struct JpegCapture {
    target: Lan,
    generation: u64,
    quality: Quality,
    next: Instant,
    pixels: Vec<u8>,
}

impl Drop for JpegCapture {
    fn drop(&mut self) {
        self.target.end(self.generation);
    }
}

impl GraphicsCaptureApiHandler for JpegCapture {
    type Flags = (Lan, u64, Quality, Ready, Control);
    type Error = Error;

    fn new(context: Context<Self::Flags>) -> Result<Self, Error> {
        let (target, generation, quality, ready, control) = context.flags;
        let _ = ready.send(Ok(Some(control)));
        Ok(Self {
            target,
            generation,
            quality,
            next: Instant::now(),
            pixels: Vec::new(),
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), Error> {
        let now = Instant::now();
        // Allow a little scheduling jitter without dropping every other 60 Hz frame.
        if now + Duration::from_millis(2) < self.next {
            return Ok(());
        }
        self.next = (self.next + self.quality.interval)
            .max(now + self.quality.interval - Duration::from_millis(2));
        let (width, height) = (frame.width(), frame.height());
        if width == 0 || height == 0 {
            return Ok(());
        }
        let buffer = frame.buffer()?;
        let pixels = buffer.as_nopadding_buffer(&mut self.pixels);
        let source = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, pixels)
            .ok_or("Invalid capture buffer dimensions")?;
        let edge = width.max(height);
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, self.quality.jpeg);
        if edge > self.quality.edge {
            let width = (width * self.quality.edge / edge).max(1);
            let height = (height * self.quality.edge / edge).max(1);
            let resized = image::imageops::resize(&source, width, height, FilterType::Triangle);
            encoder.encode_image(&resized)?;
        } else {
            encoder.encode_image(&source)?;
        }
        self.target.publish(self.generation, jpeg);
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Error> {
        self.target.end(self.generation);
        Ok(())
    }
}

pub fn start(
    target: Lan,
    quality: Quality,
    reserve: impl FnOnce() -> Option<u64> + Send + 'static,
) -> Result<Option<Control>, Error> {
    let (ready, result) = mpsc::channel();
    std::thread::Builder::new()
        .name("mirrors-capture".into())
        .spawn(move || {
            let alive = Arc::new(Mutex::new(true));
            let completion = run(target, quality, reserve, &ready, alive.clone());
            *alive.lock().unwrap() = false;
            let _ = ready.send(completion.map(|()| None));
        })?;
    result.recv()?
}

fn run(
    target: Lan,
    quality: Quality,
    reserve: impl FnOnce() -> Option<u64>,
    ready: &Ready,
    alive: Arc<Mutex<bool>>,
) -> Result<(), Error> {
    // The picker owns an HWND and a WinRT apartment. Keep it and the capture
    // session on this same Windows thread.
    let item = match GraphicsCapturePicker::pick_item() {
        Ok(Some(item)) => item,
        Ok(None) | Err(PickerError::Canceled) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let Some(generation) = reserve() else {
        return Ok(());
    };
    let control = Control {
        thread_id: unsafe { GetCurrentThreadId() },
        alive,
    };
    let flags = (target.clone(), generation, quality, ready.clone(), control);
    let settings = Settings::new(
        item,
        CursorCaptureSettings::Default,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        flags,
    );
    let result = JpegCapture::start(settings);
    target.end(generation);
    result.map_err(Into::into)
}
