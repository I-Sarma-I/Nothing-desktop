use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedDevice {
    pub name: String,
    pub address: u64,
    pub connected: bool,
}

impl PairedDevice {
    pub fn display_name(&self) -> &str {
        if is_headphone_one(&self.name) {
            "Nothing Headphone (1)"
        } else {
            &self.name
        }
    }

    pub fn address_text(&self) -> String {
        (0..6)
            .rev()
            .map(|index| format!("{:02X}", (self.address >> (index * 8)) & 0xFF))
            .collect::<Vec<_>>()
            .join(":")
    }

    pub fn address_suffix(&self) -> String {
        let address = self.address_text();
        format!("ID {}", &address[address.len().saturating_sub(8)..])
    }

}

pub fn is_headphone_one(name: &str) -> bool {
    let normalized = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>();
    normalized.eq_ignore_ascii_case("NothingHeadphone1")
        || normalized.eq_ignore_ascii_case("Headphone1")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDeviceSet {
    pub devices: Vec<PairedDevice>,
    pub selected_address: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct SavedDevice {
    #[serde(rename = "Name", alias = "name")]
    name: String,
    #[serde(rename = "Address", alias = "address")]
    address: u64,
}

#[derive(Serialize, Deserialize)]
struct Document {
    #[serde(rename = "Devices", alias = "devices")]
    devices: Vec<SavedDevice>,
    #[serde(rename = "SelectedAddress", alias = "selectedAddress", default)]
    selected_address: Option<u64>,
}

pub struct DeviceLibrary {
    pub path: PathBuf,
}

impl DeviceLibrary {
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    pub fn load(&self) -> io::Result<SavedDeviceSet> {
        if !self.exists() {
            return Ok(SavedDeviceSet {
                devices: Vec::new(),
                selected_address: None,
            });
        }
        let raw = fs::read(&self.path)?;
        let document: Document = serde_json::from_slice(&raw).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("The saved device list could not be read. It has not been overwritten: {error}"),
            )
        })?;
        if document.devices.iter().any(|device| !valid(&device.name, device.address)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The saved device list is invalid. It has not been overwritten.",
            ));
        }
        let mut seen = HashSet::new();
        let devices = document
            .devices
            .into_iter()
            .filter(|device| seen.insert(device.address))
            .filter(|device| is_headphone_one(&device.name))
            .map(|device| PairedDevice {
                name: device.name,
                address: device.address,
                connected: false,
            })
            .collect::<Vec<_>>();
        let selected_address = document
            .selected_address
            .filter(|address| devices.iter().any(|device| device.address == *address));
        Ok(SavedDeviceSet {
            devices,
            selected_address,
        })
    }

    pub fn save(&self, devices: &[PairedDevice], selected_address: Option<u64>) -> io::Result<()> {
        let mut seen = HashSet::new();
        let devices = devices
            .iter()
            .filter(|device| seen.insert(device.address))
            .map(|device| SavedDevice {
                name: device.name.clone(),
                address: device.address,
            })
            .collect::<Vec<_>>();
        if devices.iter().any(|device| !valid(&device.name, device.address)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A saved device must have a name and a valid Bluetooth address.",
            ));
        }
        let selected_address = selected_address.filter(|address| {
            devices.iter().any(|device| device.address == *address)
        });
        let serialized = serde_json::to_vec_pretty(&Document {
            devices,
            selected_address,
        })
        .map_err(io::Error::other)?;
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let temporary = self.path.with_extension("json.tmp");
        let result = (|| {
            fs::write(&temporary, serialized)?;
            replace_atomically(&temporary, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

fn valid(name: &str, address: u64) -> bool {
    !name.trim().is_empty() && (1..=0xFFFF_FFFF_FFFF).contains(&address)
}

#[cfg(windows)]
fn replace_atomically(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let source = source.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_atomically(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

pub fn local_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|path| path.join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("NothingDesktop")
}
