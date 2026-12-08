//! Values under `HKEY_CURRENT_USER`.

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

/// A string as Windows takes it: UTF-16, ending in a zero.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn error(code: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

/// The raw bytes of the value `name` of the key `key`, of the type `flags` allows;
/// `None` when it is not there or cannot be read.
fn read(key: &str, name: &str, flags: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(name));
    let mut size: u32 = 0;
    // SAFETY: the strings end in a zero; without a buffer the call only reports the size.
    let found = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), flags, ptr::null_mut(), ptr::null_mut(), &mut size)
    };
    if found != ERROR_SUCCESS {
        return None;
    }
    // A value that grew in between is read at the next call.
    let mut data = vec![0u8; size as usize + 2];
    let mut size = data.len() as u32;
    // SAFETY: `data` holds `size` bytes.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            flags,
            ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if found != ERROR_SUCCESS {
        return None;
    }
    data.truncate(size as usize);
    Some(data)
}

/// The number (`DWORD`) value `name` of the key `key`, if there is one.
pub(super) fn read_number(key: &str, name: &str) -> Option<u32> {
    let data = read(key, name, RRF_RT_REG_DWORD)?;
    Some(u32::from_le_bytes(data.get(..4)?.try_into().ok()?))
}

/// The string value `name` of the key `key`, if there is one.
pub(super) fn read_string(key: &str, name: &str) -> Option<String> {
    let data = read(key, name, RRF_RT_REG_SZ)?;
    let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end]))
}

/// The binary value `name` of the key `key`, if there is one.
pub(super) fn read_binary(key: &str, name: &str) -> Option<Vec<u8>> {
    read(key, name, RRF_RT_REG_BINARY)
}

/// Sets the string value `name` of the key `key`, creating the key if needed.
pub(super) fn write_string(key: &str, name: &str, value: &str) -> io::Result<()> {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    let bytes = u32::try_from(value.len() * 2).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: the strings end in a zero and `value` holds `bytes` bytes, its zero included.
    let done = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr().cast(), bytes)
    };
    if done == ERROR_SUCCESS { Ok(()) } else { Err(error(done)) }
}

/// Removes the value `name` of the key `key`; one that is not there is as good as removed.
pub(super) fn delete(key: &str, name: &str) -> io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: the strings end in a zero.
    let done = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    match done {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(error(code)),
    }
}
