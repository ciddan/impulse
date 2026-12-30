//! Hear from Windows when a device comes, goes or changes its sample rate.

use anyhow::{Context, Result};
use windows::core::{implement, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, PKEY_AudioEngine_DeviceFormat, DEVICE_STATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::devices::ensure_com;

/// Calls its function for changes, until it's dropped.
pub struct DeviceWatch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DeviceWatch {
    /// `changed` is called on a thread of Windows' own, which it mustn't hold
    /// up. One change often gives several calls.
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        ensure_com();
        let client: IMMNotificationClient = Client {
            changed: Box::new(changed),
        }
        .into();
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .context("create MMDeviceEnumerator")?;
            enumerator
                .RegisterEndpointNotificationCallback(&client)
                .context("RegisterEndpointNotificationCallback failed")?;
            Ok(Self { enumerator, client })
        }
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

#[implement(IMMNotificationClient)]
struct Client {
    changed: Box<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for Client_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        _: EDataFlow,
        _: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        (self.changed)();
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _: &PCWSTR, key: &PROPERTYKEY) -> windows::core::Result<()> {
        // Devices have many properties, and most don't matter here.
        if [PKEY_AudioEngine_DeviceFormat, PKEY_Device_FriendlyName].contains(key) {
            (self.changed)();
        }
        Ok(())
    }
}
