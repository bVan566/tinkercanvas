//! The volume of the speakers or headphones Windows plays sound through.
//!
//! A thread of its own talks to Windows' audio service, which tells it when the
//! volume or the device changes, so nothing is asked for over and over.

use engine::log;
use engine::widgets::wake;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, STGM_READ,
};
use windows::core::{PCWSTR, Result, implement};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// `None` when nothing is connected to play sound.
    pub device: Option<String>,
    /// From 0 to 1.
    pub level: f32,
    pub muted: bool,
}

enum Ask {
    /// Windows says the volume changed.
    Look,
    /// Another device became the default one.
    Device,
    Level(f32),
    Mute(bool),
    Quit,
}

/// Follows the volume until dropped.
pub struct Sound {
    ask: Sender<Ask>,
    state: Arc<Mutex<Option<State>>>,
}

impl Sound {
    pub fn start() -> Option<Self> {
        let (ask, asked) = channel();
        let state = Arc::new(Mutex::new(None));
        let (theirs, news) = (state.clone(), ask.clone());
        std::thread::Builder::new()
            .name("sound".into())
            .spawn(move || unsafe {
                // Undone only if it was done: S_OK, or S_FALSE when the thread had it already.
                let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                if let Err(e) = follow(&asked, &news, &theirs) {
                    log!("sound is not available: {e}");
                }
                if com {
                    CoUninitialize();
                }
            })
            .ok()?;
        Some(Self { ask, state })
    }

    /// `None` until it is known.
    pub fn state(&self) -> Option<State> {
        self.state.lock().unwrap().clone()
    }

    pub fn set_level(&self, level: f32) {
        let _ = self.ask.send(Ask::Level(level.clamp(0.0, 1.0)));
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.ask.send(Ask::Mute(muted));
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::Quit);
    }
}

/// The default device, and the request to be told of changes to its volume.
struct Endpoint {
    name: String,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

impl Endpoint {
    unsafe fn open(devices: &IMMDeviceEnumerator, news: &Sender<Ask>) -> Result<Self> {
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let callback = VolumeNews(news.clone()).into();
            volume.RegisterControlChangeNotify(&callback)?;
            Ok(Self { name, volume, callback })
        }
    }

    unsafe fn state(&self) -> Result<State> {
        unsafe {
            Ok(State {
                device: Some(self.name.clone()),
                level: self.volume.GetMasterVolumeLevelScalar()?,
                muted: self.volume.GetMute()?.as_bool(),
            })
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

unsafe fn follow(asked: &Receiver<Ask>, news: &Sender<Ask>, state: &Mutex<Option<State>>) -> Result<()> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IMMNotificationClient = DeviceNews(news.clone()).into();
        devices.RegisterEndpointNotificationCallback(&client)?;
        let mut endpoint = Endpoint::open(&devices, news).ok();
        loop {
            // A device that was unplugged a moment ago reads as none.
            let now = endpoint.as_ref().and_then(|e| e.state().ok()).unwrap_or_default();
            if state.lock().unwrap().replace(now.clone()) != Some(now) {
                wake();
            }
            let Some(first) = asked.recv().ok() else { break };
            let (mut level, mut muted, mut reopen, mut quit) = (None, None, false, false);
            // Dragging the slider asks more often than Windows answers: only the latest counts.
            for ask in std::iter::once(first).chain(asked.try_iter()) {
                match ask {
                    Ask::Look => {}
                    Ask::Device => reopen = true,
                    Ask::Level(v) => level = Some(v),
                    Ask::Mute(m) => muted = Some(m),
                    Ask::Quit => quit = true,
                }
            }
            if let Some(e) = &endpoint {
                if let Some(v) = level {
                    let _ = e.volume.SetMasterVolumeLevelScalar(v, std::ptr::null());
                }
                if let Some(m) = muted {
                    let _ = e.volume.SetMute(m, std::ptr::null());
                }
            }
            if quit {
                break;
            }
            if reopen {
                drop(endpoint.take());
                endpoint = Endpoint::open(&devices, news).ok();
            }
        }
        drop(endpoint);
        devices.UnregisterEndpointNotificationCallback(&client)
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeNews(Sender<Ask>);

impl IAudioEndpointVolumeCallback_Impl for VolumeNews_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        let _ = self.0.send(Ask::Look);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNews(Sender<Ask>);

impl IMMNotificationClient_Impl for DeviceNews_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eMultimedia {
            let _ = self.0.send(Ask::Device);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}
