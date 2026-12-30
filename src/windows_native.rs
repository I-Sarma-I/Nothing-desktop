use crate::storage::PairedDevice;
use std::io;
use std::mem::size_of;
use std::ptr;
use windows_sys::Win32::Devices::Bluetooth::{
    BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BluetoothFindDeviceClose,
    BluetoothFindFirstDevice, BluetoothFindNextDevice, SOCKADDR_BTH,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows_sys::Win32::Devices::Properties::{DEVPROP_TYPE_BYTE, DEVPROP_TYPE_UINT32};
use windows_sys::Win32::Foundation::{DEVPROPKEY, GetLastError};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::{GUID, w};

const _: [(); 30] = [(); size_of::<SOCKADDR_BTH>()];
const _: [(); 560] = [(); size_of::<BLUETOOTH_DEVICE_INFO>()];

pub fn discover() -> io::Result<Vec<PairedDevice>> {
    let mut search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnRemembered: 1,
        fReturnConnected: 1,
        ..Default::default()
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let handle = unsafe { BluetoothFindFirstDevice(&mut search, &mut info) };
    if handle.is_null() {
        let error = unsafe { GetLastError() };
        if matches!(error, 0 | 259 | 1168) {
            return Ok(Vec::new());
        }
        return Err(io::Error::from_raw_os_error(error as i32));
    }

    let mut devices = Vec::new();
    let result = loop {
        if info.fAuthenticated != 0 || info.fRemembered != 0 {
            let name_len = info.szName.iter().position(|character| *character == 0).unwrap_or(info.szName.len());
            let name = String::from_utf16_lossy(&info.szName[..name_len]);
            let address = unsafe { info.Address.Anonymous.ullLong };
            devices.push(PairedDevice {
                name,
                address,
                connected: info.fConnected != 0,
            });
        }
        info.dwSize = size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
        if unsafe { BluetoothFindNextDevice(handle, &mut info) } == 0 {
            let error = unsafe { GetLastError() };
            if matches!(error, 0 | 259) {
                break Ok(());
            }
            break Err(io::Error::from_raw_os_error(error as i32));
        }
    };
    unsafe { BluetoothFindDeviceClose(handle) };
    result?;
    devices.sort_by(|left, right| {
        let left_nothing = left.name.to_ascii_lowercase().contains("nothing");
        let right_nothing = right.name.to_ascii_lowercase().contains("nothing");
        right_nothing
            .cmp(&left_nothing)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    devices.dedup_by_key(|device| device.address);
    Ok(devices)
}

pub fn read_windows_battery(address: u64) -> Option<u8> {
    let present = CM_GETIDLIST_FILTER_PRESENT;
    let mut length = 0u32;
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut length, ptr::null(), present) } != CR_SUCCESS
        || length > 4_000_000
    {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    if unsafe { CM_Get_Device_ID_ListW(ptr::null(), buffer.as_mut_ptr(), length, present) } != CR_SUCCESS {
        return None;
    }
    let mac = format!("{address:012X}");
    let candidates = buffer
        .split(|character| *character == 0)
        .filter(|identifier| !identifier.is_empty())
        .map(String::from_utf16_lossy)
        .filter(|identifier| {
            identifier.starts_with("BTH") && identifier.to_ascii_uppercase().contains(&mac)
        })
        .collect::<Vec<_>>();
    let mut candidates = candidates;
    candidates.sort_by_key(|identifier| !identifier.to_ascii_uppercase().contains("0000111E"));

    for identifier in candidates {
        let wide = identifier.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let mut node = 0u32;
        if unsafe { CM_Locate_DevNodeW(&mut node, wide.as_ptr(), 0) } != CR_SUCCESS {
            continue;
        }
        let key = DEVPROPKEY {
            fmtid: GUID {
                data1: 0x104E_A319,
                data2: 0x6EE2,
                data3: 0x4701,
                data4: [0xBD, 0x47, 0x8D, 0xDB, 0xF4, 0x25, 0xBB, 0xE5],
            },
            pid: 2,
        };
        let mut property_type = 0u32;
        let mut bytes = [0u8; 4];
        let mut size = bytes.len() as u32;
        if unsafe {
            CM_Get_DevNode_PropertyW(
                node,
                &key,
                &mut property_type,
                bytes.as_mut_ptr(),
                &mut size,
                0,
            )
        } != CR_SUCCESS
        {
            continue;
        }
        let value = match (property_type, size) {
            (DEVPROP_TYPE_BYTE, 1) => u32::from(bytes[0]),
            (DEVPROP_TYPE_UINT32, 4) => u32::from_le_bytes(bytes),
            _ => continue,
        };
        if value <= 100 {
            return Some(value as u8);
        }
    }
    None
}

pub fn open_bluetooth_settings() -> io::Result<()> {
    launch_settings(w!("ms-settings:bluetooth"))
}

pub fn open_sound_settings() -> io::Result<()> {
    launch_settings(w!("ms-settings:sound"))
}

pub fn local_time_string() -> String {
    let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond)
}

pub fn local_date_stamp() -> String {
    let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    format!("{:04}{:02}{:02}-{:02}{:02}", time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute)
}

fn launch_settings(uri: windows_sys::core::PCWSTR) -> io::Result<()> {
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            w!("open"),
            uri,
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
