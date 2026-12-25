use image::{
    codecs::png::PngEncoder,
    imageops::{self, FilterType},
    ExtendedColorType, ImageEncoder, RgbImage,
};
use serde::Deserialize;
use std::{
    fs::File,
    io::{self, BufRead, BufWriter, Write},
    mem::{size_of, zeroed},
    path::PathBuf,
    ptr::null_mut,
    slice,
    sync::mpsc::{sync_channel, RecvTimeoutError},
    thread::sleep,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, BOOL, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT},
    Graphics::{
        Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
        Gdi::{
            BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
            ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
            HDC, HGDIOBJ, SRCCOPY,
        },
    },
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    },
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::{
            EnumWindows, GetForegroundWindow, GetSystemMetrics, GetWindowRect,
            GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
            IsWindowVisible, SetForegroundWindow, ShowWindow, SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE,
        },
    },
};

mod wgc;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    dest: PathBuf,
    window: Option<String>,
    process: Option<String>,
    #[serde(default)]
    foreground: bool,
    crop: Option<String>,
    max_width: Option<i32>,
}

pub fn run() -> io::Result<()> {
    // Desktop and DWM coordinates must be physical pixels on scaled monitors.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "winrpc-capture/1")?;
    stdout.flush()?;

    let use_wgc = std::env::var("WINRPC_CAPTURE_WGC").as_deref() == Ok("1");
    let (send, receive) = sync_channel(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let mut session = None;
    loop {
        let line = if session.is_some() {
            match receive.recv_timeout(Duration::from_secs(3)) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    session = None;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(line) = receive.recv() else { break };
            line
        };
        let result = serde_json::from_str::<Request>(&line?)
            .map_err(|_| "bad-capture-request".to_string())
            .and_then(|request| capture(request, use_wgc, &mut session));
        let reply = match result {
            Ok(()) => serde_json::json!({ "ok": true }),
            Err(error) => serde_json::json!({ "ok": false, "error": error }),
        };
        writeln!(stdout, "{reply}")?;
        stdout.flush()?;
    }
    Ok(())
}

fn capture(
    request: Request,
    use_wgc: bool,
    session: &mut Option<wgc::Session>,
) -> Result<(), String> {
    let target = match (request.window.as_deref(), request.process.as_deref()) {
        (None | Some(""), None | Some("")) => None,
        (title, process) => Some(find_window(title, process)?),
    };
    let mut frame = match target {
        Some(hwnd) => {
            prepare_window(hwnd, request.foreground)?;
            if use_wgc {
                match wgc::capture(session, hwnd) {
                    Ok(frame) => crop_frame(frame, request.crop.as_deref())?,
                    Err(_) => capture_desktop(window_bounds(hwnd)?, request.crop.as_deref())?,
                }
            } else {
                capture_desktop(window_bounds(hwnd)?, request.crop.as_deref())?
            }
        }
        None => {
            *session = None;
            let bounds = RECT {
                left: 0,
                top: 0,
                right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
                bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
            };
            capture_desktop(bounds, request.crop.as_deref())?
        }
    };
    if let Some(max_width) = request.max_width.filter(|&max| max > 0) {
        let width = max_width as u32;
        if frame.width() > width {
            let height = (f64::from(frame.height()) * f64::from(width) / f64::from(frame.width()))
                .round_ties_even()
                .max(1.0) as u32;
            frame = imageops::resize(&frame, width, height, FilterType::CatmullRom);
        }
    }

    let mut file = BufWriter::new(File::create(&request.dest).map_err(|error| error.to_string())?);
    PngEncoder::new(&mut file)
        .write_image(
            frame.as_raw(),
            frame.width(),
            frame.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())
}

struct WindowSearch {
    title: Option<String>,
    pids: Option<Vec<u32>>,
    best: Option<(HWND, i64)>,
}

fn find_window(title: Option<&str>, process: Option<&str>) -> Result<HWND, String> {
    let mut search = WindowSearch {
        title: title
            .filter(|title| !title.is_empty())
            .map(str::to_lowercase),
        pids: process
            .filter(|name| !name.is_empty())
            .map(process_ids)
            .transpose()?,
        best: None,
    };
    unsafe {
        EnumWindows(
            Some(match_window),
            (&mut search as *mut WindowSearch) as LPARAM,
        )
    };
    search
        .best
        .map(|(hwnd, _)| hwnd)
        .ok_or_else(|| "window-not-found".into())
}

fn process_ids(process: &str) -> Result<Vec<u32>, String> {
    let process = process.to_lowercase();
    let desired = process.strip_suffix(".exe").unwrap_or(&process);
    let mut ids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err("process-enumeration-failed".into());
        }
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = Process32FirstW(snapshot, &mut entry);
        while found != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            if name.strip_suffix(".exe").unwrap_or(&name) == desired {
                ids.push(entry.th32ProcessID);
            }
            found = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    if ids.is_empty() {
        Err("process-not-found".into())
    } else {
        Ok(ids)
    }
}

unsafe extern "system" fn match_window(hwnd: HWND, param: LPARAM) -> BOOL {
    let search = &mut *(param as *mut WindowSearch);
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    if let Some(pids) = &search.pids {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !pids.contains(&pid) {
            return 1;
        }
    }
    if let Some(title) = &search.title {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }
        let mut text = vec![0; len as usize + 1];
        let copied = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) as usize;
        if !String::from_utf16_lossy(&text[..copied])
            .to_lowercase()
            .contains(title)
        {
            return 1;
        }
    }
    let mut rect = zeroed();
    if GetWindowRect(hwnd, &mut rect) != 0 {
        let area = i64::from(rect.right - rect.left) * i64::from(rect.bottom - rect.top);
        if search.best.is_none_or(|(_, best_area)| area > best_area) {
            search.best = Some((hwnd, area));
        }
    }
    1
}

fn prepare_window(hwnd: HWND, foreground: bool) -> Result<(), String> {
    unsafe {
        if IsIconic(hwnd) != 0 {
            if !foreground {
                return Err("window-minimized".into());
            }
            ShowWindow(hwnd, SW_RESTORE);
            sleep(Duration::from_millis(400));
        }
        if foreground && GetForegroundWindow() != hwnd {
            SetForegroundWindow(hwnd);
            sleep(Duration::from_millis(300));
        }
    }
    Ok(())
}

fn window_bounds(hwnd: HWND) -> Result<RECT, String> {
    unsafe {
        let mut rect = zeroed();
        let status = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        );
        if status != 0 && GetWindowRect(hwnd, &mut rect) == 0 {
            return Err("bad-bounds".into());
        }
        Ok(rect)
    }
}

fn crop(bounds: RECT, input: Option<&str>) -> Result<RECT, String> {
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    if width <= 0 || height <= 0 {
        return Err("bad-bounds".into());
    }
    let Some(input) = input.filter(|input| !input.is_empty()) else {
        return Ok(bounds);
    };
    let values = input
        .split(',')
        .map(|part| part.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "bad-crop")?;
    let [mut x, mut y, mut w, mut h] = values.as_slice() else {
        return Err("bad-crop".into());
    };
    if values.iter().any(|n| !n.is_finite()) {
        return Err("bad-crop".into());
    }
    if values.iter().all(|&n| n <= 1.0) {
        x *= f64::from(width);
        y *= f64::from(height);
        w *= f64::from(width);
        h *= f64::from(height);
    }

    let x = x.round_ties_even().max(0.0) as i32;
    let y = y.round_ties_even().max(0.0) as i32;
    let w = w.min(f64::from(width - x)).round_ties_even() as i32;
    let h = h.min(f64::from(height - y)).round_ties_even() as i32;
    if w <= 0 || h <= 0 {
        return Err("bad-crop".into());
    }
    let left = bounds.left + x;
    let top = bounds.top + y;
    Ok(RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    })
}

fn crop_frame(frame: RgbImage, input: Option<&str>) -> Result<RgbImage, String> {
    let rect = crop(
        RECT {
            left: 0,
            top: 0,
            right: frame.width() as i32,
            bottom: frame.height() as i32,
        },
        input,
    )?;
    if rect.left == 0
        && rect.top == 0
        && rect.right as u32 == frame.width()
        && rect.bottom as u32 == frame.height()
    {
        return Ok(frame);
    }
    Ok(imageops::crop_imm(
        &frame,
        rect.left as u32,
        rect.top as u32,
        (rect.right - rect.left) as u32,
        (rect.bottom - rect.top) as u32,
    )
    .to_image())
}

struct CaptureDc {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}

impl Drop for CaptureDc {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.memory, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            ReleaseDC(null_mut(), self.screen);
        }
    }
}

fn capture_desktop(bounds: RECT, input: Option<&str>) -> Result<RgbImage, String> {
    let rect = crop(bounds, input)?;
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err("screen-capture-unavailable".into());
        }
        let mut dc = CaptureDc {
            screen,
            memory: null_mut(),
            bitmap: null_mut(),
            old: null_mut(),
        };
        dc.memory = CreateCompatibleDC(screen);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut pixels = null_mut();
        dc.bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if dc.memory.is_null() || dc.bitmap.is_null() || pixels.is_null() {
            return Err("screen-capture-buffer-failed".into());
        }
        dc.old = SelectObject(dc.memory, dc.bitmap);
        if dc.old.is_null()
            || BitBlt(
                dc.memory, 0, 0, width, height, screen, rect.left, rect.top, SRCCOPY,
            ) == 0
            || GdiFlush() == 0
        {
            return Err("screen-capture-failed".into());
        }
        let len = width as usize * height as usize * 4;
        let bgrx = slice::from_raw_parts(pixels.cast::<u8>(), len);
        let rgb = bgrx
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
            .collect();
        RgbImage::from_raw(width as u32, height as u32, rgb).ok_or_else(|| "bad-frame".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_scales_and_clamps_relative_to_the_capture_area() {
        let bounds = RECT {
            left: -100,
            top: 80,
            right: 900,
            bottom: 580,
        };
        let rect = crop(bounds, Some("0.1,0.2,1,0.6")).unwrap();
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 180, 900, 480)
        );
        assert!(crop(bounds, Some("1001,0,10,10")).is_err());
        assert!(crop(bounds, Some("NaN,0,1,1")).is_err());
    }
}
