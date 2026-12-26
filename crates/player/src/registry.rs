//! Windows のレジストリを読む。

use krkrz_core::registry::{Data, Place};

#[cfg(windows)]
pub fn read(place: Place) -> Option<Data> {
    use std::ptr::null_mut;

    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            HKEY_CLASSES_ROOT, HKEY_CURRENT_CONFIG, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS,
            REG_DWORD, RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
        },
    };

    const KINDS: u32 = RRF_RT_REG_DWORD | RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;

    let root = match place.root.to_ascii_uppercase().as_str() {
        "HKEY_CLASSES_ROOT" => HKEY_CLASSES_ROOT,
        "HKEY_CURRENT_CONFIG" => HKEY_CURRENT_CONFIG,
        "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKEY_USERS" => HKEY_USERS,
        _ => return None,
    };
    let [key, name] =
        [place.key, place.name].map(|text| -> Vec<u16> { text.encode_utf16().chain([0]).collect() });
    let mut kind = 0;
    let mut size = 0;
    // SAFETY: 文字列は 0 で終わり、書き込み先は `size` バイト以上ある。
    let mut get = |target: *mut u16, size: &mut u32| unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            KINDS,
            &mut kind,
            target.cast(),
            size,
        )
    };
    if get(null_mut(), &mut size) != ERROR_SUCCESS {
        return None;
    }
    let mut units = vec![0u16; size.div_ceil(2) as usize];
    if get(units.as_mut_ptr(), &mut size) != ERROR_SUCCESS {
        return None;
    }
    if kind == REG_DWORD {
        return Some(Data::Number(
            u32::from(*units.first()?) | u32::from(*units.get(1)?) << 16,
        ));
    }
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    Some(Data::Text(String::from_utf16_lossy(&units[..end])))
}

#[cfg(not(windows))]
pub fn read(_: Place) -> Option<Data> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reads_windows_version() {
        let place = |name| Place {
            root: "HKEY_LOCAL_MACHINE",
            key: r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            name,
        };
        assert!(
            matches!(read(place("CurrentBuildNumber")), Some(Data::Text(text)) if text.parse::<u32>().is_ok())
        );
        assert!(matches!(
            read(place("CurrentMajorVersionNumber")),
            Some(Data::Number(10..))
        ));
        assert_eq!(read(place("krkrz-rs")), None);
    }
}
