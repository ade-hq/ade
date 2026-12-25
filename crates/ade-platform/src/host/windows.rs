//! Windows: the display adapters on the PCI bus that Plug and Play has present, read from the
//! registry, with their PCI location from Plug and Play (local-engines.md 2.2, ADE-26). Adapter
//! LUIDs change at every boot, so the id comes from the PCI location instead. DXCore tells which
//! adapter is the processor's own graphics and the memory the OS lets it use.

use super::{GpuBackend, GpuDevice};

const AMD_VENDOR: u16 = 0x1002;
const NVIDIA_VENDOR: u16 = 0x10de;
const INTEL_VENDOR: u16 = 0x8086;

/// The highest device number on a PCI bus.
const LAST_DEVICE: u8 = 0x1f;
/// The highest function number of a PCI device.
const LAST_FUNCTION: u8 = 7;

/// The values the registry keeps for one display adapter.
struct AdapterValues {
    /// The hardware key under `Enum\PCI`, such as `VEN_1002&DEV_744C&SUBSYS_0E3B1002&REV_C8`.
    hardware: String,
    /// `DEVPKEY_Device_BusNumber` and `DEVPKEY_Device_Address` from Plug and Play, numbers that
    /// are never translated [cm-property].
    bus_and_address: Option<(u32, u32)>,
    /// `LocationInformation` as stored, for an adapter Plug and Play gives no numbers for.
    location: Option<String>,
    /// `DriverDesc` of the driver key.
    driver_description: Option<String>,
    /// `DeviceDesc` of the device key, such as `@oem12.inf,%amd744c.1%;AMD Radeon RX 7900 XTX`.
    device_description: Option<String>,
    /// `HardwareInformation.qwMemorySize` as stored.
    memory: Option<Vec<u8>>,
}

/// The device of an adapter, or `None` without a location or with a vendor no engine runs on.
fn adapter_device(values: AdapterValues) -> Option<GpuDevice> {
    // The stored location still names the card when Plug and Play gives no numbers or ones that
    // are no PCI address.
    let id = values
        .bus_and_address
        .and_then(|(bus, address)| address_id(bus, address))
        .or_else(|| location_id(values.location.as_deref()?))?;
    let backends = vendor_backends(hardware_vendor(&values.hardware)?)?;
    let name = values
        .driver_description
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            let description = values.device_description?;
            let name = description_name(&description);
            (!name.is_empty()).then(|| name.to_owned())
        })
        .unwrap_or(values.hardware);
    Some(GpuDevice {
        id,
        backends,
        name,
        total_bytes: values
            .memory
            .as_deref()
            .and_then(memory_bytes)
            .filter(|bytes| *bytes > 0),
        available_bytes: None,
        unified: false,
    })
}

/// The compute stacks of a vendor's cards on Windows (local-engines.md 3: Strata runs `hip` on
/// AMD and `cuda13` on NVIDIA), or `None` for a vendor whose adapter no engine runs on, such as
/// the display of a virtual machine or a server's management controller.
fn vendor_backends(vendor: u16) -> Option<Vec<GpuBackend>> {
    match vendor {
        AMD_VENDOR => Some(vec![GpuBackend::Hip, GpuBackend::Vulkan]),
        NVIDIA_VENDOR => Some(vec![GpuBackend::Cuda13, GpuBackend::Vulkan]),
        INTEL_VENDOR => Some(vec![GpuBackend::Vulkan]),
        _ => None,
    }
}

/// The id of Plug and Play's bus number and address; a PCI address holds the device in its high
/// word and the function in its low word [cm-property].
fn address_id(bus: u32, address: u32) -> Option<String> {
    pci_id(
        u8::try_from(bus).ok()?,
        u8::try_from(address >> 16).ok()?,
        u8::try_from(address & 0xffff).ok()?,
    )
}

/// The id of a stored `LocationInformation`. The registry usually keeps an indirect text with the
/// numbers in its last parentheses, `@System32\drivers\pci.sys,#65536;PCI bus %1, device %2,
/// function %3;(3,0,0)`, and otherwise the finished text, `PCI bus 3, device 0, function 0`, whose
/// words Windows translates; either way only the three numbers count, in this order.
fn location_id(location: &str) -> Option<String> {
    let location = location.trim();
    let numbers = match location
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('('))
    {
        Some((_, numbers)) => numbers,
        None if location.starts_with('@') => return None,
        None => location,
    };
    let mut numbers = numbers
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let bus: u8 = numbers.next()?.parse().ok()?;
    let device: u8 = numbers.next()?.parse().ok()?;
    let function: u8 = numbers.next()?.parse().ok()?;
    if numbers.next().is_some() {
        return None;
    }
    pci_id(bus, device, function)
}

/// The id of a card in a PCI slot. Windows names no PCI domain here, so the domain is `0`, in the
/// form of the Linux id (local-engines.md 2.2): one card has one id on both systems.
fn pci_id(bus: u8, device: u8, function: u8) -> Option<String> {
    (device <= LAST_DEVICE && function <= LAST_FUNCTION)
        .then(|| format!("pci:0000:{bus:02x}:{device:02x}.{function:x}"))
}

/// The vendor of `VEN_1002&DEV_744C&…`.
fn hardware_vendor(hardware: &str) -> Option<u16> {
    hardware_number(hardware, "VEN_")
}

/// The vendor and device ids of `VEN_1002&DEV_744C&…`, which name the chip.
fn hardware_chip(hardware: &str) -> Option<(u16, u16)> {
    Some((
        hardware_number(hardware, "VEN_")?,
        hardware_number(hardware, "DEV_")?,
    ))
}

/// The four hexadecimal digits after `field` in a hardware key.
fn hardware_number(hardware: &str, field: &str) -> Option<u16> {
    let start = hardware.to_ascii_uppercase().find(field)? + field.len();
    let digits = hardware.get(start..start + 4)?;
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

/// What DXCore tells of one adapter [dxcore-property].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoreAdapter {
    /// The PCI vendor and device ids of its `HardwareID`.
    vendor: u32,
    device: u32,
    /// `IsIntegrated`: the GPU is part of the processor and shares system memory.
    integrated: bool,
    /// The memory the OS lets the adapter use: `DedicatedAdapterMemory`, `DedicatedSystemMemory`
    /// and `SharedSystemMemory` together; None when one of them gives no reading.
    memory: Option<u64>,
}

/// The device as DXCore sees its chip: the processor's own graphics is `unified`, sized by the
/// memory the OS lets it use, with no free reading (local-engines.md 2.2, ADE-26). DXCore names
/// no PCI location, so the adapter is found by the vendor and device ids of `chip`: they name the
/// chip, and whether a GPU is part of the processor is a property of its chip, so adapters with
/// the same ids agree. A device DXCore does not list stays as the registry has it.
fn with_core_reading(
    mut device: GpuDevice,
    chip: Option<(u16, u16)>,
    adapters: &[CoreAdapter],
) -> GpuDevice {
    let Some((vendor, product)) = chip else {
        return device;
    };
    let same_chip = adapters.iter().find(|adapter| {
        adapter.vendor == u32::from(vendor) && adapter.device == u32::from(product)
    });
    if let Some(adapter) = same_chip.filter(|adapter| adapter.integrated) {
        device.unified = true;
        device.total_bytes = adapter.memory.filter(|bytes| *bytes > 0);
        device.available_bytes = None;
    }
    device
}

/// The text after the last `;` of an indirect description, or the whole text.
fn description_name(description: &str) -> &str {
    description
        .rsplit_once(';')
        .map_or(description, |(_, name)| name)
        .trim()
}

/// The memory size as the registry stores `HardwareInformation.qwMemorySize`, eight
/// little-endian bytes. The older 32-bit `HardwareInformation.MemorySize` is never read: it is
/// wrong for a card past 4 GiB, and nothing tells a wrong value from a right one.
fn memory_bytes(stored: &[u8]) -> Option<u64> {
    let bytes: [u8; 8] = stored.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

// Sources read on 2026-12-25:
// [cm-property] https://learn.microsoft.com/en-us/windows-hardware/drivers/install/devpkey-device-address
// and https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_devnode_propertyw
// [dxcore-property] https://learn.microsoft.com/en-us/windows/win32/dxcore/dxcore_interface/ne-dxcore_interface-dxcoreadapterproperty
// and https://github.com/microsoft/DirectX-Headers/blob/main/include/directx/dxcore_interface.h
// (the property values, the interface ids and the order of the methods)
// [dxcore-factory] https://learn.microsoft.com/en-us/windows/win32/api/dxcore/nf-dxcore-dxcorecreateadapterfactory

/// Blocking: a walk of the PCI devices in the registry, a Plug and Play query for each display
/// adapter, and the adapter list of DXCore.
#[cfg(windows)]
pub(super) fn gpu_devices() -> Vec<GpuDevice> {
    let adapters = dxcore::adapters().unwrap_or_default();
    registry::display_adapters()
        .into_iter()
        .filter_map(|values| {
            let chip = hardware_chip(&values.hardware);
            adapter_device(values).map(|device| with_core_reading(device, chip, &adapters))
        })
        .collect()
}

#[cfg(windows)]
mod registry {
    use std::ffi::{OsStr, OsString, c_void};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };

    use super::AdapterValues;

    const PCI_DEVICES: &str = r"SYSTEM\CurrentControlSet\Enum\PCI";
    const DRIVER_KEYS: &str = r"SYSTEM\CurrentControlSet\Control\Class";
    /// The device setup class of display adapters.
    const DISPLAY_CLASS: &str = "{4d36e968-e325-11ce-bfc1-08002be10318}";
    /// A registry key name has at most 255 characters.
    const KEY_NAME_UNITS: usize = 256;
    /// Longer text values are not adapter names or locations.
    const TEXT_UNITS: usize = 1024;
    /// The memory size of the adapter as a QWORD, which reaches past 4 GiB.
    const QWORD_MEMORY: &str = "HardwareInformation.qwMemorySize";

    /// The present display adapters, in the order of their keys.
    pub(super) fn display_adapters() -> Vec<AdapterValues> {
        let mut adapters = Vec::new();
        for hardware in subkeys(PCI_DEVICES) {
            let hardware_key = format!(r"{PCI_DEVICES}\{hardware}");
            for instance in subkeys(&hardware_key) {
                let key = format!(r"{hardware_key}\{instance}");
                let display = text(&key, "ClassGUID")
                    .is_some_and(|class| class.eq_ignore_ascii_case(DISPLAY_CLASS));
                // Plug and Play keeps the volatile `Control` key only while the device is
                // present; a removed card keeps the rest of its keys.
                if !display || !key_exists(&format!(r"{key}\Control")) {
                    continue;
                }
                let driver_name = text(&key, "Driver");
                let driver = driver_name.map(|name| format!(r"{DRIVER_KEYS}\{name}"));
                let driver = driver.as_deref();
                adapters.push(AdapterValues {
                    bus_and_address: super::plug_and_play::bus_and_address(&format!(
                        r"PCI\{hardware}\{instance}"
                    )),
                    location: text(&key, "LocationInformation"),
                    hardware: hardware.clone(),
                    driver_description: driver.and_then(|driver| text(driver, "DriverDesc")),
                    device_description: text(&key, "DeviceDesc"),
                    memory: driver.and_then(memory),
                });
            }
        }
        adapters
    }

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain([0]).collect()
    }

    fn open(key: &str) -> Result<HKEY, u32> {
        let name = wide(key);
        let root = HKEY_LOCAL_MACHINE;
        let mut handle: HKEY = ptr::null_mut();
        // SAFETY: the name is NUL terminated and the handle is written only on success.
        let status = unsafe { RegOpenKeyExW(root, name.as_ptr(), 0, KEY_READ, &mut handle) };
        if status == ERROR_SUCCESS {
            Ok(handle)
        } else {
            Err(status)
        }
    }

    fn close(handle: HKEY) {
        // SAFETY: the handle came from a successful RegOpenKeyExW and is closed once.
        unsafe { RegCloseKey(handle) };
    }

    /// A key that exists, even one this user may not open.
    fn key_exists(key: &str) -> bool {
        match open(key) {
            Ok(handle) => {
                close(handle);
                true
            }
            Err(status) => status != ERROR_FILE_NOT_FOUND,
        }
    }

    fn subkeys(key: &str) -> Vec<String> {
        let Ok(handle) = open(key) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        let mut buffer = [0u16; KEY_NAME_UNITS];
        for index in 0.. {
            let mut length = buffer.len() as u32;
            // SAFETY: the handle is open, and length is the number of UTF-16 units the buffer
            // holds; the optional out parameters are null.
            let status = unsafe {
                RegEnumKeyExW(
                    handle,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let units = buffer.get(..length as usize).unwrap_or_default();
            names.push(OsString::from_wide(units).to_string_lossy().into_owned());
        }
        close(handle);
        names
    }

    /// A value read into `buffer`, with the number of bytes written.
    fn value(key: &str, name: &str, flags: u32, buffer: &mut [u8]) -> Option<usize> {
        let (key, name) = (wide(key), wide(name));
        let mut size = buffer.len() as u32;
        // SAFETY: both names are NUL terminated and size is the writable byte count of buffer.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                ptr::null_mut(),
                buffer.as_mut_ptr().cast::<c_void>(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS).then_some(size as usize)
    }

    fn text(key: &str, name: &str) -> Option<String> {
        let mut buffer = vec![0u8; TEXT_UNITS * size_of::<u16>()];
        let size = value(key, name, RRF_RT_REG_SZ, &mut buffer)?;
        let units: Vec<u16> = buffer
            .get(..size)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        Some(OsString::from_wide(&units).to_string_lossy().into_owned())
    }

    fn memory(driver: &str) -> Option<Vec<u8>> {
        let mut buffer = [0u8; 8];
        let size = value(driver, QWORD_MEMORY, RRF_RT_REG_QWORD, &mut buffer)?;
        buffer.get(..size).map(<[u8]>::to_vec)
    }
}

/// The PCI location of a device that Plug and Play has present.
#[cfg(windows)]
mod plug_and_play {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_Device_Address, DEVPKEY_Device_BusNumber, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;

    /// The bus number and address of the device `instance` (`PCI\VEN_…\…`), or `None` when it is
    /// not present or Plug and Play gives no numbers.
    pub(super) fn bus_and_address(instance: &str) -> Option<(u32, u32)> {
        let instance: Vec<u16> = OsStr::new(instance).encode_wide().chain([0]).collect();
        let mut node = 0u32;
        // SAFETY: the instance id is NUL terminated and the node is written only on success.
        let status =
            unsafe { CM_Locate_DevNodeW(&mut node, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
        if status != CR_SUCCESS {
            return None;
        }
        Some((
            number(node, &DEVPKEY_Device_BusNumber)?,
            number(node, &DEVPKEY_Device_Address)?,
        ))
    }

    fn number(node: u32, key: &DEVPROPKEY) -> Option<u32> {
        let mut kind: DEVPROPTYPE = 0;
        let mut value = [0u8; 4];
        let mut size = value.len() as u32;
        // SAFETY: the node came from CM_Locate_DevNodeW, and size is the writable byte count of
        // value.
        let status = unsafe {
            CM_Get_DevNode_PropertyW(node, key, &mut kind, value.as_mut_ptr(), &mut size, 0)
        };
        (status == CR_SUCCESS && kind == DEVPROP_TYPE_UINT32 && size == 4)
            .then(|| u32::from_le_bytes(value))
    }
}

/// DXCore, the adapter list of Windows 10 2004 and later [dxcore-factory], called through the
/// method tables of its COM interfaces in the order its header declares them [dxcore-property].
#[cfg(windows)]
mod dxcore {
    use std::ffi::c_void;
    use std::marker::PhantomData;
    use std::ptr;

    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows_sys::core::{GUID, HRESULT};

    use super::CoreAdapter;

    const IID_ADAPTER_FACTORY: GUID = GUID::from_u128(0x78ee5945_c36e_4b13_a669_005dd11c0f06);
    const IID_ADAPTER_LIST: GUID = GUID::from_u128(0x526c7776_40e9_459b_b711_f32ad76dfc28);
    const IID_ADAPTER: GUID = GUID::from_u128(0xf0db4c7f_fe5a_42a2_bd62_f2a6cf6fc83e);
    /// `DXCORE_ADAPTER_ATTRIBUTE_D3D12_CORE_COMPUTE`: adapters that run compute, every graphics
    /// adapter among them.
    const CORE_COMPUTE: GUID = GUID::from_u128(0x248e2800_a793_4724_abaa_23a6de1be090);

    /// `DXCoreAdapterProperty::HardwareID`, a `DXCoreHardwareID` of four `u32`: vendor, device,
    /// subsystem and revision.
    const HARDWARE_ID: u32 = 3;
    const DEDICATED_ADAPTER_MEMORY: u32 = 7;
    const DEDICATED_SYSTEM_MEMORY: u32 = 8;
    const SHARED_SYSTEM_MEMORY: u32 = 9;
    /// A C++ `bool`, one byte.
    const IS_INTEGRATED: u32 = 12;

    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    type CreateFactory = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;

    /// `IDXCoreAdapterFactory` up to `CreateAdapterList`.
    #[repr(C)]
    struct FactoryMethods {
        /// `QueryInterface` and `AddRef`, which hold their places.
        unknown: [usize; 2],
        release: Release,
        create_adapter_list: unsafe extern "system" fn(
            *mut c_void,
            u32,
            *const GUID,
            *const GUID,
            *mut *mut c_void,
        ) -> HRESULT,
    }

    /// `IDXCoreAdapterList` up to `GetAdapterCount`.
    #[repr(C)]
    struct ListMethods {
        /// `QueryInterface` and `AddRef`, which hold their places.
        unknown: [usize; 2],
        release: Release,
        get_adapter:
            unsafe extern "system" fn(*mut c_void, u32, *const GUID, *mut *mut c_void) -> HRESULT,
        get_adapter_count: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    /// `IDXCoreAdapter` up to `GetProperty`.
    #[repr(C)]
    struct AdapterMethods {
        /// `QueryInterface` and `AddRef`, which hold their places.
        unknown: [usize; 2],
        release: Release,
        /// `IsValid`, `IsAttributeSupported` and `IsPropertySupported`, which hold their places.
        checks: [usize; 3],
        get_property: unsafe extern "system" fn(*mut c_void, u32, usize, *mut c_void) -> HRESULT,
    }

    /// Every method table starts with the three of `IUnknown`.
    trait Methods {
        fn release(&self) -> Release;
    }

    impl Methods for FactoryMethods {
        fn release(&self) -> Release {
            self.release
        }
    }

    impl Methods for ListMethods {
        fn release(&self) -> Release {
            self.release
        }
    }

    impl Methods for AdapterMethods {
        fn release(&self) -> Release {
            self.release
        }
    }

    /// One reference to a COM object whose method table is `M`, released on drop.
    struct Interface<M: Methods> {
        object: *mut c_void,
        methods: PhantomData<M>,
    }

    impl<M: Methods> Interface<M> {
        /// The object a successful call wrote to `object`, or `None` for a failed call or a null
        /// object. The value is made only then, as dropping it releases the object through its
        /// method table.
        fn new(status: HRESULT, object: *mut c_void) -> Option<Self> {
            (status >= 0 && !object.is_null()).then(|| Self {
                object,
                methods: PhantomData,
            })
        }

        fn methods(&self) -> &M {
            // SAFETY: a COM object starts with a pointer to its method table, which lives as
            // long as the object; the interface id of the call that made it names `M`.
            unsafe { &**self.object.cast::<*const M>() }
        }
    }

    impl<M: Methods> Drop for Interface<M> {
        fn drop(&mut self) {
            // SAFETY: the reference is held once and released once.
            unsafe { (self.methods().release())(self.object) };
        }
    }

    /// The adapters DXCore lists, or `None` where DXCore is missing or refuses.
    pub(super) fn adapters() -> Option<Vec<CoreAdapter>> {
        let name: Vec<u16> = "dxcore.dll\0".encode_utf16().collect();
        // SAFETY: the name is NUL terminated, and only the system folder is searched.
        let module =
            unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        let adapters = list(module);
        // SAFETY: the module was loaded above, and `list` released every object it made.
        unsafe { FreeLibrary(module) };
        adapters
    }

    fn list(module: HMODULE) -> Option<Vec<CoreAdapter>> {
        // SAFETY: the module is loaded and the name is NUL terminated.
        let create =
            unsafe { GetProcAddress(module, c"DXCoreCreateAdapterFactory".as_ptr().cast()) }?;
        // SAFETY: `DXCoreCreateAdapterFactory(REFIID, void**)` returns an HRESULT
        // [dxcore-factory].
        let create = unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFactory>(create)
        };
        let mut object = ptr::null_mut();
        // SAFETY: the interface id and the out pointer are valid for the call.
        let status = unsafe { create(&IID_ADAPTER_FACTORY, &mut object) };
        let factory = Interface::<FactoryMethods>::new(status, object)?;
        let mut object = ptr::null_mut();
        // SAFETY: the factory is live; one attribute is passed, and the ids and the out pointer
        // are valid for the call.
        let status = unsafe {
            (factory.methods().create_adapter_list)(
                factory.object,
                1,
                &CORE_COMPUTE,
                &IID_ADAPTER_LIST,
                &mut object,
            )
        };
        let list = Interface::<ListMethods>::new(status, object)?;
        // SAFETY: the list is live.
        let count = unsafe { (list.methods().get_adapter_count)(list.object) };
        let mut adapters = Vec::new();
        for index in 0..count {
            let mut object = ptr::null_mut();
            // SAFETY: the list is live, and the id and the out pointer are valid for the call.
            let status = unsafe {
                (list.methods().get_adapter)(list.object, index, &IID_ADAPTER, &mut object)
            };
            if let Some(adapter) = Interface::<AdapterMethods>::new(status, object) {
                adapters.extend(reading(&adapter));
            }
        }
        Some(adapters)
    }

    /// The reading of one adapter, or `None` without its hardware ids or its integrated flag.
    fn reading(adapter: &Interface<AdapterMethods>) -> Option<CoreAdapter> {
        let [vendor, device, _, _] = property::<[u32; 4]>(adapter, HARDWARE_ID)?;
        let integrated = property::<u8>(adapter, IS_INTEGRATED)? != 0;
        let memory = [
            DEDICATED_ADAPTER_MEMORY,
            DEDICATED_SYSTEM_MEMORY,
            SHARED_SYSTEM_MEMORY,
        ]
        .into_iter()
        .try_fold(0u64, |sum, kind| {
            sum.checked_add(property::<u64>(adapter, kind)?)
        });
        Some(CoreAdapter {
            vendor,
            device,
            integrated,
            memory,
        })
    }

    /// The property `kind` as a value of the plain type the header gives it.
    fn property<T: Copy + Default>(adapter: &Interface<AdapterMethods>, kind: u32) -> Option<T> {
        let mut value = T::default();
        // SAFETY: the adapter is live, and the buffer holds `size_of::<T>()` bytes, the size of
        // the property's type, which has no invalid bit pattern.
        let status = unsafe {
            (adapter.methods().get_property)(
                adapter.object,
                kind,
                size_of::<T>(),
                (&raw mut value).cast(),
            )
        };
        (status >= 0).then_some(value)
    }

    #[cfg(test)]
    mod tests {
        use std::ptr;

        /// On a host without a GPU DXCore still lists, and the calls through the method tables
        /// return.
        #[test]
        fn dxcore_lists_its_adapters_through_the_method_tables() {
            let adapters = super::adapters();
            assert!(adapters.is_some());
        }

        /// `E_FAIL`, the status of a call that failed.
        const FAILED: super::HRESULT = 0x8000_4005_u32.cast_signed();

        /// A failed call that leaves the out pointer null makes no interface, and nothing is
        /// released.
        #[test]
        fn a_failed_call_with_a_null_object_makes_no_interface() {
            let interface = super::Interface::<super::AdapterMethods>::new(FAILED, ptr::null_mut());
            assert!(interface.is_none());
        }

        /// A call that reports success but leaves the out pointer null makes no interface, and
        /// nothing is released.
        #[test]
        fn a_successful_call_with_a_null_object_makes_no_interface() {
            let interface = super::Interface::<super::AdapterMethods>::new(0, ptr::null_mut());
            assert!(interface.is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(hardware: &str, location: &str, memory: &[u8]) -> AdapterValues {
        AdapterValues {
            hardware: hardware.to_owned(),
            bus_and_address: None,
            location: Some(location.to_owned()),
            driver_description: None,
            device_description: Some("@oem1.inf,%amd744c%;AMD Radeon RX 7900 XTX".to_owned()),
            memory: Some(memory.to_vec()),
        }
    }

    const AMD: &str = "VEN_1002&DEV_744C&SUBSYS_0E3B1002&REV_C8";
    const FIRST_SLOT: &str = "PCI bus 3, device 0, function 0";
    const GIB_24: [u8; 8] = 0x6_0000_0000_u64.to_le_bytes();

    #[test]
    fn an_amd_adapter_takes_its_id_from_the_location_and_its_name_from_the_description() {
        let device = adapter_device(adapter(AMD, FIRST_SLOT, &GIB_24));
        assert_eq!(
            device,
            Some(GpuDevice {
                id: "pci:0000:03:00.0".to_owned(),
                backends: vec![GpuBackend::Hip, GpuBackend::Vulkan],
                name: "AMD Radeon RX 7900 XTX".to_owned(),
                total_bytes: Some(24 << 30),
                available_bytes: None,
                unified: false,
            })
        );
    }

    #[test]
    fn a_translated_location_gives_the_same_id_and_a_wrong_one_none() {
        let location = "PCI-Bus 10, Gerät 31, Funktion 7";
        assert_eq!(location_id(location).as_deref(), Some("pci:0000:0a:1f.7"));
        assert_eq!(location_id("PCI bus 3, device 0"), None);
        assert_eq!(location_id("PCI bus 3, device 32, function 0"), None);
        assert_eq!(location_id("PCI bus 3, device 0, function 8"), None);
        assert_eq!(location_id("PCI bus 256, device 0, function 0"), None);
        assert_eq!(location_id("PCI bus 3, device 0, function 0, 1"), None);
    }

    /// `LocationInformation` as the registry stores it for the card on bus 3.
    const STORED_LOCATION: &str =
        r"@System32\drivers\pci.sys,#65536;PCI bus %1, device %2, function %3;(3,0,0)";

    #[test]
    fn the_stored_indirect_location_gives_the_numbers_of_its_last_parentheses() {
        let device = adapter_device(adapter(AMD, STORED_LOCATION, &GIB_24)).unwrap();
        assert_eq!(device.id, "pci:0000:03:00.0");
        let moved =
            r"@System32\drivers\pci.sys,#65536;PCI bus %1, device %2, function %3;(67,31,7)";
        assert_eq!(location_id(moved).as_deref(), Some("pci:0000:43:1f.7"));
        let unfilled = r"@System32\drivers\pci.sys,#65536;PCI bus %1, device %2, function %3";
        assert_eq!(location_id(unfilled), None);
        assert_eq!(location_id(r"@pci.sys,#65536;PCI bus %1;(3,0)"), None);
    }

    #[test]
    fn plug_and_play_numbers_give_the_id_before_any_text() {
        let mut values = adapter(AMD, STORED_LOCATION, &GIB_24);
        // Bus 0x43, device 0 in the high word, function 1 in the low word.
        values.bus_and_address = Some((0x43, 0x0000_0001));
        assert_eq!(adapter_device(values).unwrap().id, "pci:0000:43:00.1");
        let mut values = adapter(AMD, "", &GIB_24);
        values.location = None;
        values.bus_and_address = Some((3, 0x001f_0007));
        assert_eq!(adapter_device(values).unwrap().id, "pci:0000:03:1f.7");
        // Numbers that are no PCI address leave the stored location to name the card.
        let mut values = adapter(AMD, STORED_LOCATION, &GIB_24);
        values.bus_and_address = Some((256, 0));
        assert_eq!(adapter_device(values).unwrap().id, "pci:0000:03:00.0");
        assert_eq!(address_id(256, 0), None);
        assert_eq!(address_id(3, 0x0020_0000), None);
        assert_eq!(address_id(3, 0x0000_0008), None);
    }

    #[test]
    fn two_cards_of_one_model_keep_apart_by_slot() {
        let second = "PCI bus 67, device 0, function 0";
        let first = adapter_device(adapter(AMD, FIRST_SLOT, &GIB_24)).unwrap();
        let other = adapter_device(adapter(AMD, second, &GIB_24)).unwrap();
        assert_eq!(first.name, other.name);
        assert_eq!(other.id, "pci:0000:43:00.0");
    }

    #[test]
    fn the_driver_name_comes_first_and_nvidia_and_intel_take_their_backends() {
        let mut values = adapter(
            "ven_10de&dev_2684&subsys_16f310de&rev_a1",
            "PCI bus 1, device 0, function 0",
            &GIB_24,
        );
        values.driver_description = Some(" NVIDIA GeForce RTX 4090 ".to_owned());
        let device = adapter_device(values).unwrap();
        assert_eq!(device.name, "NVIDIA GeForce RTX 4090");
        assert_eq!(device.backends, [GpuBackend::Cuda13, GpuBackend::Vulkan]);
        assert_eq!(device.total_bytes, Some(24 << 30));
        let intel = "VEN_8086&DEV_A780&SUBSYS_7D981462&REV_04";
        let intel = adapter_device(adapter(intel, "PCI bus 0, device 2, function 0", &[])).unwrap();
        assert_eq!(intel.backends, [GpuBackend::Vulkan]);
        assert_eq!(intel.id, "pci:0000:00:02.0");
    }

    #[test]
    fn an_adapter_without_a_memory_reading_lists_with_none() {
        // Four bytes are the 32-bit size, which is never read.
        let four = 0x2000_0000_u32.to_le_bytes();
        for stored in [&[][..], &[0; 8], &[1, 2, 3], &four] {
            let device = adapter_device(adapter(AMD, FIRST_SLOT, stored)).unwrap();
            assert_eq!(device.total_bytes, None);
        }
        let mut unread = adapter(AMD, FIRST_SLOT, &[]);
        unread.memory = None;
        assert_eq!(adapter_device(unread).unwrap().total_bytes, None);
    }

    #[test]
    fn an_adapter_without_a_location_or_of_another_vendor_is_left_out() {
        assert_eq!(adapter_device(adapter(AMD, "on the board", &GIB_24)), None);
        let mut unlocated = adapter(AMD, "", &GIB_24);
        unlocated.location = None;
        assert_eq!(adapter_device(unlocated), None);
        assert_eq!(
            adapter_device(adapter("DEV_744C", FIRST_SLOT, &GIB_24)),
            None
        );
        let virtual_display = "VEN_1414&DEV_008E&SUBSYS_00000000&REV_00";
        assert_eq!(
            adapter_device(adapter(virtual_display, FIRST_SLOT, &GIB_24)),
            None
        );
        let mut nameless = adapter(AMD, FIRST_SLOT, &GIB_24);
        nameless.device_description = None;
        assert_eq!(adapter_device(nameless).unwrap().name, AMD);
    }

    /// An AMD APU's graphics: the registry knows its 512 MiB carve-out.
    const APU: &str = "VEN_1002&DEV_150E&SUBSYS_8B3D103C&REV_C1";
    const MIB_512: [u8; 8] = 0x2000_0000_u64.to_le_bytes();

    /// The device the registry and DXCore give together, as `gpu_devices` joins them.
    fn joined(values: AdapterValues, adapters: &[CoreAdapter]) -> Option<GpuDevice> {
        let chip = hardware_chip(&values.hardware);
        adapter_device(values).map(|device| with_core_reading(device, chip, adapters))
    }

    fn core(vendor: u32, device: u32, integrated: bool, memory: Option<u64>) -> CoreAdapter {
        CoreAdapter {
            vendor,
            device,
            integrated,
            memory,
        }
    }

    #[test]
    fn the_chip_of_a_hardware_key_is_its_vendor_and_device_ids() {
        assert_eq!(hardware_chip(APU), Some((0x1002, 0x150e)));
        assert_eq!(
            hardware_chip("ven_8086&dev_7d55&subsys_0"),
            Some((0x8086, 0x7d55))
        );
        assert_eq!(hardware_chip("VEN_1002&DEV_15"), None);
        assert_eq!(hardware_chip("VEN_1002&SUBSYS_0E3B1002"), None);
    }

    #[test]
    fn the_processors_own_graphics_is_unified_and_sized_by_the_memory_the_os_lets_it_use() {
        // 512 MiB of its own and 15.5 GiB of shared system memory.
        let adapters = [
            core(0x1002, 0x744c, false, Some(24 << 30)),
            core(0x1002, 0x150e, true, Some(16 << 30)),
        ];
        let location = "PCI bus 197, device 0, function 0";
        assert_eq!(
            joined(adapter(APU, location, &MIB_512), &adapters),
            Some(GpuDevice {
                id: "pci:0000:c5:00.0".to_owned(),
                backends: vec![GpuBackend::Hip, GpuBackend::Vulkan],
                name: "AMD Radeon RX 7900 XTX".to_owned(),
                total_bytes: Some(16 << 30),
                available_bytes: None,
                unified: true,
            })
        );
        // The discrete card keeps the memory of the registry.
        let discrete = joined(adapter(AMD, FIRST_SLOT, &GIB_24), &adapters).unwrap();
        assert!(!discrete.unified);
        assert_eq!(discrete.total_bytes, Some(24 << 30));
        // Intel's graphics of the processor the same way.
        let intel = "VEN_8086&DEV_7D55&SUBSYS_0C1A1028&REV_08";
        let intel_core = [core(0x8086, 0x7d55, true, Some(17_045_651_456))];
        let graphics = joined(
            adapter(intel, "PCI bus 0, device 2, function 0", &[]),
            &intel_core,
        )
        .unwrap();
        assert!(graphics.unified);
        assert_eq!(graphics.total_bytes, Some(17_045_651_456));
    }

    #[test]
    fn without_a_dxcore_reading_an_adapter_stays_as_the_registry_has_it() {
        let location = "PCI bus 197, device 0, function 0";
        let alone = joined(adapter(APU, location, &MIB_512), &[]).unwrap();
        assert!(!alone.unified);
        assert_eq!(alone.total_bytes, Some(512 << 20));
        // Another chip of the same vendor says nothing of this one.
        let other = [core(0x1002, 0x1681, true, Some(16 << 30))];
        assert!(
            !joined(adapter(APU, location, &MIB_512), &other)
                .unwrap()
                .unified
        );
        // Integrated with a memory reading missing: unified, and unknown is never enough.
        let unread = [core(0x1002, 0x150e, true, None)];
        let device = joined(adapter(APU, location, &MIB_512), &unread).unwrap();
        assert!(device.unified);
        assert_eq!((device.total_bytes, device.available_bytes), (None, None));
    }
}
