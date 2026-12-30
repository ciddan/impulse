//! Plays what programs send to a virtual surround device on the headphones.
//!
//! VB-CABLE is a device that nothing is connected to. Set to 7.1, programs send
//! it all channels of a film, and Windows lets others hear what it plays.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use windows::core::{implement, w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, SetEvent,
    WaitForMultipleObjects,
};

use super::flow::Flow;
use super::{After, Processor, Sound, CHANNELS, RATE};
use crate::devices::ensure_com;

/// A program has stopped when nothing came for this long. Then the echo dies
/// away, and the headphones get nothing more until something plays again.
const STOPPED: Duration = Duration::from_millis(60);
/// The longest echo, and what's still on its way.
const ENDING: Duration = Duration::from_secs(3);
/// Silence for this long is nothing playing: a paused program may go on with it,
/// and so may the cable by itself.
const SILENT: Duration = Duration::from_secs(10);
/// Less than the smallest step of 24 bits. The cable's silence isn't quite 0.
const SILENCE: f32 = 1e-7;
/// Before trying again when a device refuses.
const AGAIN: Duration = Duration::from_secs(1);

/// What plays now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Playing {
    #[default]
    Nothing,
    Stereo,
    Surround,
    Failed(String),
}

enum Order {
    Sound(Sound),
    Processor(Box<Processor>),
    After(Box<After>),
    Stop,
}

/// Takes the sound instead of the headphones, which get silence. For tests.
pub type Instead = Box<dyn FnMut(&[[f32; 2]]) + Send>;

/// Plays until it's dropped.
pub struct Live {
    orders: Sender<Order>,
    ordered: Arc<Event>,
    thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    playing: Mutex<Playing>,
    gaps: AtomicUsize,
    /// How much faster the headphones' clock is, in parts per million.
    step: AtomicU32,
}

impl Live {
    /// `from` and `to` are IDs of devices. `changed` is called whenever
    /// something else plays, by the thread that plays: it mustn't take long.
    pub fn start(
        from: String,
        to: String,
        processor: Processor,
        instead: Option<Instead>,
        changed: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let (orders, received) = mpsc::channel();
        let ordered = Arc::new(Event::new()?);
        let shared = Arc::new(Shared::default());
        let mut player = Player {
            from,
            to,
            flow: Flow::new(Box::new(processor)),
            orders: received,
            ordered: ordered.clone(),
            shared: shared.clone(),
            changed: Box::new(changed),
            instead,
        };
        let thread = thread::Builder::new()
            .name("surround".into())
            .spawn(move || player.run())
            .context("start the thread for sound")?;
        Ok(Self {
            orders,
            ordered,
            thread: Some(thread),
            shared,
        })
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
        self.ordered.set();
    }

    pub fn set(&self, sound: Sound) {
        self.order(Order::Sound(sound));
    }

    /// Use another head or room.
    pub fn replace(&self, processor: Processor) {
        self.order(Order::Processor(Box::new(processor)));
    }

    /// Something else happens to the sound afterwards.
    pub fn set_after(&self, after: After) {
        self.order(Order::After(Box::new(after)));
    }

    pub fn playing(&self) -> Playing {
        self.shared.playing.lock().unwrap().clone()
    }

    /// How often the sound had a gap, and how much faster the headphones' clock
    /// is than the other device's, in parts per million.
    pub fn health(&self) -> (usize, f32) {
        let step = f32::from_bits(self.shared.step.load(Ordering::Relaxed));
        (self.shared.gaps.load(Ordering::Relaxed), step)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.order(Order::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Event(HANDLE);

// Windows lets any thread use it.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> Result<Self> {
        Ok(Self(unsafe { CreateEventW(None, false, false, None) }?))
    }

    fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Player {
    from: String,
    to: String,
    flow: Flow,
    orders: Receiver<Order>,
    ordered: Arc<Event>,
    shared: Arc<Shared>,
    changed: Box<dyn Fn() + Send>,
    instead: Option<Instead>,
}

impl Player {
    fn run(&mut self) {
        ensure_com();
        let mut index = 0;
        // Otherwise other programs' work could make gaps in the sound.
        let priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index) };
        loop {
            match self.play() {
                Ok(()) => break,
                Err(e) => self.tell(Playing::Failed(format!("{e:#}"))),
            }
            // It was unplugged, or Windows restarts the sound.
            self.flow.clear();
            unsafe { WaitForMultipleObjects(&[self.ordered.0], false, AGAIN.as_millis() as u32) };
            if self.follow_orders() {
                break;
            }
        }
        if let Ok(priority) = priority {
            let _ = unsafe { AvRevertMmThreadCharacteristics(priority) };
        }
    }

    fn tell(&self, playing: Playing) {
        let mut now = self.shared.playing.lock().unwrap();
        if *now != playing {
            *now = playing;
            drop(now);
            (self.changed)();
        }
    }

    /// True when it's time to stop.
    fn follow_orders(&mut self) -> bool {
        while let Ok(order) = self.orders.try_recv() {
            match order {
                Order::Sound(sound) => self.flow.set(sound),
                Order::Processor(processor) => self.flow.replace(processor),
                Order::After(after) => self.flow.set_after(after),
                Order::Stop => return true,
            }
        }
        false
    }

    /// Play until told to stop, or until a device fails.
    fn play(&mut self) -> Result<()> {
        let input = Input::open(&self.from).context("Can't listen to the surround device")?;
        let output = Output::open(&self.to).context("Can't play on the headphones")?;
        let volume = Volume::of(&self.from)?;
        let mut loud = volume.now();
        let mut ears = vec![[0.0f32; 2]; output.size];
        // None until something plays.
        let mut last: Option<Instant> = None;
        // When there was more than silence.
        let mut sounded = Instant::now();
        let mut running = false;
        self.tell(Playing::Nothing);
        input.start()?;
        loop {
            let events = [self.ordered.0, input.event.0, output.event.0];
            let wait = if running { 200 } else { 1000 };
            let woken = unsafe { WaitForMultipleObjects(&events, false, wait) };
            if woken == WAIT_FAILED {
                bail!(windows::core::Error::from_thread());
            }
            if self.follow_orders() {
                return Ok(());
            }
            while let Some(packet) = input.packet()? {
                let now = Instant::now();
                if !packet.is_silent() {
                    sounded = now;
                } else if !running && last.is_none() {
                    // It can wait until there's something to hear.
                    continue;
                }
                let at_once = last.is_some_and(|last| now - last <= STOPPED);
                self.flow.goes_on(at_once);
                if !at_once {
                    // Something plays after a pause. The echo of what was
                    // before may still be there, and goes on.
                    if running {
                        self.flow.fill_up();
                    } else {
                        self.flow.clear();
                    }
                }
                last = Some(now);
                self.flow.put(packet.samples());
            }
            let Some(heard) = last else { continue };
            let since = heard.elapsed();
            if !running {
                if !self.flow.is_ready() && since < STOPPED {
                    continue;
                }
                loud = volume.now();
                output.start()?;
                self.flow.begin();
                running = true;
            }
            let playing = match self.flow.is_stereo() {
                true => Playing::Stereo,
                false => Playing::Surround,
            };
            self.tell(playing);

            let free = output.free()?;
            if free == 0 {
                continue;
            }
            if since > ENDING || sounded.elapsed() > SILENT {
                output.stop()?;
                running = false;
                last = None;
                self.flow.clear();
                self.tell(Playing::Nothing);
                continue;
            }
            if since > STOPPED {
                self.flow.fill_up();
            }
            let ears = &mut ears[..free];
            // What has been played since then is on its way, but never more than
            // a packet of it.
            let on_its_way = match since > STOPPED {
                true => 0.0,
                false => (since.as_secs_f64() * RATE as f64).min(480.0),
            };
            self.flow.take(ears, on_its_way);
            let wanted = volume.now();
            for sample in ears.iter_mut() {
                // Over 5 ms or so, as steps would be heard.
                loud += (wanted - loud) * 0.004;
                *sample = sample.map(|v| v * loud);
            }
            if let Some(instead) = &mut self.instead {
                instead(ears);
                ears.fill([0.0; 2]);
            }
            output.put(ears)?;
            self.shared.gaps.store(self.flow.gaps, Ordering::Relaxed);
            let step = ((self.flow.step() - 1.0) * 1e6) as f32;
            self.shared.step.store(step.to_bits(), Ordering::Relaxed);
        }
    }
}

pub(super) fn device(id: &str) -> Result<IMMDevice> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        Ok(all.GetDevice(&HSTRING::from(id))?)
    }
}

/// 32-bit float at `RATE`.
fn format(channels: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    /// Says that the rest of the format is filled in.
    const EXTENSIBLE: u16 = 0xfffe;
    /// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.
    const FLOAT: windows::core::GUID =
        windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    let frame = channels * size_of::<f32>() as u16;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: EXTENSIBLE,
            nChannels: channels,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(frame),
            nBlockAlign: frame,
            wBitsPerSample: 32,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: mask,
        SubFormat: FLOAT,
    }
}

/// How many channels a device has, and which.
fn channels(client: &IAudioClient) -> Result<(u16, u32)> {
    unsafe {
        let format = client.GetMixFormat()?;
        let channels = (*format).nChannels;
        let extra = usize::from((*format).cbSize);
        let more = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
        let mask = match extra >= more {
            true => (*format.cast::<WAVEFORMATEXTENSIBLE>()).dwChannelMask,
            false => 0,
        };
        CoTaskMemFree(Some(format as *const _));
        Ok((channels, mask))
    }
}

/// How many channels a device plays at once.
pub fn channel_count(id: &str) -> Result<u16> {
    ensure_com();
    let client: IAudioClient = unsafe { device(id)?.Activate(CLSCTX_ALL, None) }?;
    Ok(channels(&client)?.0)
}

/// Where each of a device's channels goes in a film's order, if anywhere.
fn places(mask: u32) -> Vec<Option<usize>> {
    /// The speakers of 7.1 as Windows has them in its mask, in our order: the
    /// fronts, centre, LFE, rears and sides.
    const SPEAKERS: [u32; CHANNELS] = [0x1, 0x2, 0x4, 0x8, 0x10, 0x20, 0x200, 0x400];
    // With only two surrounds they stand at the sides, whatever they're called.
    let only_two = mask & 0x600 == 0;
    (0..32)
        .map(|bit| 1 << bit)
        .filter(|speaker| mask & speaker != 0)
        .map(|speaker| {
            let place = SPEAKERS.iter().position(|s| *s == speaker)?;
            Some(if only_two && place > 3 {
                place + 2
            } else {
                place
            })
        })
        .collect()
}

const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

struct Input {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: Event,
    places: Vec<Option<usize>>,
}

impl Input {
    fn open(id: &str) -> Result<Self> {
        unsafe {
            let client: IAudioClient = device(id)?.Activate(CLSCTX_ALL, None)?;
            let (channels, mask) = channels(&client)?;
            if channels < 6 {
                bail!("It isn't set to 5.1 or 7.1");
            }
            let mut places = places(mask);
            places.resize(channels.into(), None);
            let format = format(channels, mask);
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | CONVERT;
            // A tenth of a second, to lose nothing when this thread is late.
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                1_000_000,
                0,
                &format.Format,
                None,
            )?;
            let event = Event::new()?;
            client.SetEventHandle(event.0)?;
            Ok(Self {
                capture: client.GetService()?,
                client,
                event,
                places,
            })
        }
    }

    fn start(&self) -> Result<()> {
        Ok(unsafe { self.client.Start() }?)
    }

    fn packet(&self) -> Result<Option<Packet<'_>>> {
        unsafe {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(None);
            }
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            self.capture
                .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let samples = match silent || data.is_null() {
                true => &[][..],
                false => std::slice::from_raw_parts(
                    data.cast::<f32>(),
                    frames as usize * self.places.len(),
                ),
            };
            Ok(Some(Packet {
                input: self,
                frames,
                samples,
            }))
        }
    }
}

struct Packet<'a> {
    input: &'a Input,
    frames: u32,
    /// Empty when it's silent.
    samples: &'a [f32],
}

impl Packet<'_> {
    fn is_silent(&self) -> bool {
        self.samples.iter().all(|s| s.abs() < SILENCE)
    }

    fn samples(&self) -> impl Iterator<Item = [f32; CHANNELS]> + '_ {
        let places = &self.input.places;
        (0..self.frames as usize).map(move |n| {
            let mut film = [0.0; CHANNELS];
            if let Some(samples) = self.samples.get(n * places.len()..) {
                for (place, sample) in places.iter().zip(samples) {
                    if let Some(place) = place {
                        film[*place] = *sample;
                    }
                }
            }
            film
        })
    }
}

impl Drop for Packet<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.input.capture.ReleaseBuffer(self.frames) };
    }
}

struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: Event,
    size: usize,
}

impl Output {
    fn open(id: &str) -> Result<Self> {
        unsafe {
            let client: IAudioClient = device(id)?.Activate(CLSCTX_ALL, None)?;
            // The shortest that Windows allows.
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK | CONVERT,
                0,
                0,
                &format(2, 0x3).Format,
                None,
            )?;
            let event = Event::new()?;
            client.SetEventHandle(event.0)?;
            Ok(Self {
                render: client.GetService()?,
                size: client.GetBufferSize()? as usize,
                client,
                event,
            })
        }
    }

    fn start(&self) -> Result<()> {
        // Something to play while the first sound is made.
        self.put(&vec![[0.0; 2]; self.free()?])?;
        Ok(unsafe { self.client.Start() }?)
    }

    fn stop(&self) -> Result<()> {
        unsafe {
            self.client.Stop()?;
            Ok(self.client.Reset()?)
        }
    }

    /// How many samples there's room for.
    fn free(&self) -> Result<usize> {
        let waiting = unsafe { self.client.GetCurrentPadding() }? as usize;
        Ok(self.size.saturating_sub(waiting))
    }

    fn put(&self, sound: &[[f32; 2]]) -> Result<()> {
        unsafe {
            let count = sound.len() as u32;
            let data = self.render.GetBuffer(count)?;
            std::ptr::copy_nonoverlapping(sound.as_ptr(), data.cast(), sound.len());
            Ok(self.render.ReleaseBuffer(count, 0)?)
        }
    }
}

/// The volume of the surround device. Nothing plays there, so it's up to
/// Impulse to follow it, or the volume keys would do nothing.
struct Volume {
    device: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
    now: Arc<AtomicU32>,
}

impl Volume {
    fn of(id: &str) -> Result<Self> {
        unsafe {
            let device: IAudioEndpointVolume = device(id)?.Activate(CLSCTX_ALL, None)?;
            let volume = gain(
                device.GetMute()?.as_bool(),
                device.GetMasterVolumeLevelScalar()?,
            );
            let now = Arc::new(AtomicU32::new(volume.to_bits()));
            let callback: IAudioEndpointVolumeCallback = VolumeChange { now: now.clone() }.into();
            device.RegisterControlChangeNotify(&callback)?;
            Ok(Self {
                device,
                callback,
                now,
            })
        }
    }

    fn now(&self) -> f32 {
        f32::from_bits(self.now.load(Ordering::Relaxed))
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        let _ = unsafe { self.device.UnregisterControlChangeNotify(&self.callback) };
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeChange {
    now: Arc<AtomicU32>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeChange_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        if let Some(data) = unsafe { data.as_ref() } {
            let volume = gain(data.bMuted.as_bool(), data.fMasterVolume);
            self.now.store(volume.to_bits(), Ordering::Relaxed);
        }
        Ok(())
    }
}

/// How loud a slider's place is, from 0 to 1. Windows makes half as far half as
/// loud to the ear, which is close to this.
pub(super) fn gain(muted: bool, slider: f32) -> f32 {
    match muted {
        true => 0.0,
        false => slider.clamp(0.0, 1.0).powf(1.75),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_go_where_the_mask_says() {
        let in_order = |mask| places(mask).into_iter().flatten().collect::<Vec<_>>();
        assert_eq!(in_order(0x63f), [0, 1, 2, 3, 4, 5, 6, 7]);
        // Both kinds of 5.1 have their surrounds at the sides.
        assert_eq!(in_order(0x3f), [0, 1, 2, 3, 6, 7]);
        assert_eq!(in_order(0x60f), [0, 1, 2, 3, 6, 7]);
        // Height isn't used, and doesn't move the others.
        assert_eq!(places(0x100f).len(), 5);
        assert_eq!(places(0x100f)[4], None);
    }

    #[test]
    fn the_volume_is_silent_at_the_bottom_and_full_at_the_top() {
        assert_eq!((gain(false, 0.0), gain(false, 1.0)), (0.0, 1.0));
        assert_eq!(gain(true, 1.0), 0.0);
        assert!((20.0 * gain(false, 0.5).log10() + 10.5).abs() < 0.1);
    }
}
