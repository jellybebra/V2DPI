use crate::{connection, wide};
use std::{
    ffi::c_void,
    io,
    mem::size_of,
    os::windows::io::AsRawHandle,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_PARAMETER, ERROR_PROCESS_ABORTED,
        ERROR_SERVICE_ALREADY_RUNNING,
    },
    System::{Services::*, IO::CancelSynchronousIo},
};

const NAME: &str = "V2DPINetwork";
static RESUMED: AtomicBool = AtomicBool::new(false);
static STOPPING: AtomicBool = AtomicBool::new(false);

struct Handle(SC_HANDLE);

impl Handle {
    fn new(raw: SC_HANDLE) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

pub struct Service {
    handle: Handle,
}

impl Service {
    pub fn start(pid: u32) -> Result<Self, String> {
        let manager = Handle::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) })
            .map_err(|e| e.to_string())?;
        let service = Handle::new(unsafe {
            OpenServiceW(
                manager.0,
                wide(NAME).as_ptr(),
                SERVICE_START | SERVICE_QUERY_STATUS,
            )
        })
        .map_err(|e| {
            format!("Не удалось открыть службу V2DPI. Проверьте установку приложения. {e}")
        })?;
        let argument = wide(pid.to_string());
        let began = Instant::now();
        loop {
            if unsafe { StartServiceW(service.0, 1, &argument.as_ptr()) } != 0 {
                return Ok(Self { handle: service });
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_SERVICE_ALREADY_RUNNING as i32) {
                return Err(format!("Не удалось запустить службу V2DPI. {error}"));
            }
            // The previous session can still be releasing its job after sending Ended.
            if began.elapsed() >= Duration::from_secs(3) {
                return Err("Служба V2DPI уже обслуживает другое подключение".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn status(&self) -> Result<SERVICE_STATUS_PROCESS, String> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        if unsafe {
            QueryServiceStatusEx(
                self.handle.0,
                SC_STATUS_PROCESS_INFO,
                (&mut status as *mut SERVICE_STATUS_PROCESS).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(status)
    }
}

pub fn dispatch() -> bool {
    let mut name = wide(NAME);
    let entries = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        Default::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(entries.as_ptr()) != 0 }
}

pub fn stopping() -> bool {
    STOPPING.load(Ordering::Acquire)
}

pub fn take_resume() -> bool {
    RESUMED.swap(false, Ordering::AcqRel)
}

unsafe extern "system" fn control(code: u32, event: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => STOPPING.store(true, Ordering::Release),
        SERVICE_CONTROL_POWEREVENT => {
            if event == windows_sys::Win32::UI::WindowsAndMessaging::PBT_APMRESUMEAUTOMATIC {
                RESUMED.store(true, Ordering::Release);
            }
        }
        SERVICE_CONTROL_INTERROGATE => (),
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    0
}

fn report(handle: SERVICE_STATUS_HANDLE, state: u32, error: u32) -> bool {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_POWEREVENT
        } else {
            0
        },
        dwWin32ExitCode: error,
        dwWaitHint: if state == SERVICE_STOP_PENDING {
            30_000
        } else {
            0
        },
        ..Default::default()
    };
    unsafe { SetServiceStatus(handle, &status) != 0 }
}

// SCM supplies the service name followed by the single caller PID. No path,
// command line or environment can be selected by the requesting user.
unsafe extern "system" fn service_main(count: u32, args: *mut *mut u16) {
    let handle = RegisterServiceCtrlHandlerExW(wide(NAME).as_ptr(), Some(control), null_mut());
    if handle.is_null() {
        return;
    }
    let pid = if count == 2 && !args.is_null() {
        let p = *args.add(1);
        (0..=10)
            .find(|&i| *p.add(i) == 0)
            .and_then(|len| {
                String::from_utf16(std::slice::from_raw_parts(p, len))
                    .ok()?
                    .parse::<u32>()
                    .ok()
            })
            .filter(|&pid| pid != 0)
    } else {
        None
    };
    let Some(pid) = pid else {
        report(handle, SERVICE_STOPPED, ERROR_INVALID_PARAMETER);
        return;
    };
    if !report(handle, SERVICE_RUNNING, 0) {
        return;
    }
    let worker = thread::spawn(move || connection::worker(pid));
    while !worker.is_finished() && !stopping() {
        thread::sleep(Duration::from_millis(100));
    }
    if stopping() {
        report(handle, SERVICE_STOP_PENDING, 0);
        // An interrupted GUI may be holding part of a pipe frame. Unblock the
        // worker so it can drop its engines and remove the private session files.
        while !worker.is_finished() {
            CancelSynchronousIo(worker.as_raw_handle());
            thread::sleep(Duration::from_millis(100));
        }
    }
    let result = worker.join();
    let code = if stopping() || matches!(result, Ok(Ok(()))) {
        0
    } else {
        ERROR_PROCESS_ABORTED
    };
    report(handle, SERVICE_STOPPED, code);
}
