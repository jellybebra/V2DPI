use crate::vless::{parse_link, Node};
use std::{
    ffi::{c_char, CString},
    ptr, slice, str,
};

#[repr(C)]
pub struct ParsedServer {
    outbound: *mut c_char,
    name: *mut c_char,
    error: *mut c_char,
}

// The Swift caller borrows its buffer for the duration of each call.
#[no_mangle]
pub unsafe extern "C" fn v2dpi_parse_link(link: *const u8, len: usize) -> ParsedServer {
    let parse = || -> anyhow::Result<_> {
        anyhow::ensure!(!link.is_null(), "Пустая ссылка VLESS");
        let server = parse_link(str::from_utf8(unsafe { slice::from_raw_parts(link, len) })?)?;
        Ok((
            CString::new(server.node.outbound().to_string())?,
            CString::new(server.name)?,
        ))
    };
    match parse() {
        Ok((outbound, name)) => ParsedServer {
            outbound: outbound.into_raw(),
            name: name.into_raw(),
            error: ptr::null_mut(),
        },
        Err(error) => ParsedServer {
            outbound: ptr::null_mut(),
            name: ptr::null_mut(),
            error: CString::new(error.to_string())
                .unwrap_or_default()
                .into_raw(),
        },
    }
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_subscription_links(text: *const u8, len: usize) -> *mut c_char {
    if text.is_null() || len == 0 {
        return ptr::null_mut();
    }
    let bytes = unsafe { slice::from_raw_parts(text, len) };
    let result = match crate::subscription::parse_subscription(bytes) {
        Ok(nodes) => {
            serde_json::json!({"links": nodes.into_iter().map(|(_, link)| link).collect::<Vec<_>>()})
        }
        Err(error) => serde_json::json!({"error": error}),
    };
    CString::new(result.to_string())
        .unwrap_or_default()
        .into_raw()
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_outbound_identity(json: *const u8, len: usize) -> *mut c_char {
    if json.is_null() {
        return ptr::null_mut();
    }
    let bytes = unsafe { slice::from_raw_parts(json, len) };
    serde_json::from_slice(bytes)
        .ok()
        .and_then(|value| Node::import(&value).ok())
        .and_then(|node| CString::new(node.identity()).ok())
        .map_or(ptr::null_mut(), CString::into_raw)
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_free_string(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

// The editor receives the same initial text and migration as the discovery engine on Windows.
#[no_mangle]
pub unsafe extern "C" fn v2dpi_finder_source_text(json: *const u8, len: usize) -> *mut c_char {
    if json.is_null() {
        return ptr::null_mut();
    }
    serde_json::from_slice::<crate::finder_sources::FinderSources>(unsafe {
        slice::from_raw_parts(json, len)
    })
    .ok()
    .and_then(|sources| CString::new(sources.source_text).ok())
    .map_or(ptr::null_mut(), CString::into_raw)
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_finder_source_error(text: *const u8, len: usize) -> *mut c_char {
    if text.is_null() || len == 0 {
        return ptr::null_mut();
    }
    let validate = || -> anyhow::Result<()> {
        let source_text = str::from_utf8(unsafe { slice::from_raw_parts(text, len) })?.to_owned();
        crate::finder_sources::FinderSources { source_text }.validate()
    };
    validate()
        .err()
        .map(|e| CString::new(e.to_string()).unwrap_or_default().into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_serverless_builtin(data: *const u8, len: usize) -> *mut c_char {
    if data.is_null() {
        return ptr::null_mut();
    }
    let bytes = unsafe { slice::from_raw_parts(data, len) };
    let Ok(mut routing) = serde_json::from_slice(bytes) else {
        return ptr::null_mut();
    };
    crate::transport::serverless_builtin(&mut routing);
    CString::new(routing.to_string()).map_or(ptr::null_mut(), CString::into_raw)
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_uses_exit(data: *const u8, len: usize, tag: *const c_char) -> bool {
    if data.is_null() || tag.is_null() {
        return false;
    }
    let Ok(tag) = unsafe { std::ffi::CStr::from_ptr(tag) }.to_str() else {
        return false;
    };
    let Ok(p) =
        serde_json::from_slice::<serde_json::Value>(unsafe { slice::from_raw_parts(data, len) })
    else {
        return false;
    };
    crate::transport::uses(
        &p["routing"],
        &p["dns"],
        p["telegramWsFallback"].as_str(),
        tag,
    )
}

#[no_mangle]
pub unsafe extern "C" fn v2dpi_wireguard_error(text: *const u8, len: usize) -> *mut c_char {
    let bytes = if text.is_null() {
        &[][..]
    } else {
        unsafe { slice::from_raw_parts(text, len) }
    };
    crate::wireguard::validate(str::from_utf8(bytes).unwrap_or_default())
        .err()
        .map(|e| CString::new(e.to_string()).unwrap_or_default().into_raw())
        .unwrap_or(ptr::null_mut())
}

// Only the native settings owner can access the credential. The window receives
// the two display names from proton_info, never the source or the stored peer.
#[no_mangle]
pub unsafe extern "C" fn v2dpi_proton(text: *const u8, len: usize) -> *mut c_char {
    use serde_json::{json, Value};
    if text.is_null() {
        return ptr::null_mut();
    }
    let Ok(input) = serde_json::from_slice::<Value>(unsafe { slice::from_raw_parts(text, len) })
    else {
        return ptr::null_mut();
    };
    let previous = input["previous"].as_str();
    let result = if let Some(selection) = input.get("selection") {
        match crate::wireguard::select_proton(previous, selection) {
            Ok(credential) => json!({"credential":credential}),
            Err(e) => json!({"error":e.to_string()}),
        }
    } else {
        previous
            .and_then(crate::wireguard::proton_info)
            .unwrap_or_default()
    };
    CString::new(result.to_string())
        .unwrap_or_default()
        .into_raw()
}
