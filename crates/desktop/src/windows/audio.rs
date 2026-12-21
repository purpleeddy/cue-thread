//! WASAPI shared capture. The system stream comes only from an eRender
//! endpoint opened with LOOPBACK. Never fall back to a capture endpoint.
use super::Apartment;
use crate::audio::{self, Capture, Input, loopback, mono};
use std::{ptr, slice};
use webview2_com::CoTaskMemPWSTR;
use windows::{
    Win32::{
        Foundation::E_FAIL,
        Media::{
            Audio::*, KernelStreaming::WAVE_FORMAT_EXTENSIBLE,
            Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        },
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoTaskMemFree},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
    },
    core::Result,
};

struct Recording {
    reader: IAudioCaptureClient,
    client: IAudioClient,
    devices: IMMDeviceEnumerator,
    flow: EDataFlow,
    id: String,
    channels: usize,
    loopback: Option<loopback::Clock>,
}

// Match the first-frame timestamps returned by IAudioCaptureClient::GetBuffer.
fn qpc_100ns() -> Result<u64> {
    let (mut ticks, mut frequency) = (0, 0);
    // SAFETY: Both output pointers refer to live i64 values.
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
        QueryPerformanceCounter(&mut ticks)?;
    }
    if frequency <= 0 || ticks < 0 {
        return Err(E_FAIL.into());
    }
    u64::try_from(ticks as u128 * 10_000_000 / frequency as u128).map_err(|_| E_FAIL.into())
}

fn endpoint(devices: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<(IMMDevice, String)> {
    // SAFETY: This worker initialized COM. GetId allocates the returned UTF-16
    // string with CoTaskMemAlloc, which the temporary owner releases once.
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
        let id = CoTaskMemPWSTR::from(device.GetId()?).to_string();
        if id.is_empty() {
            return Err(E_FAIL.into());
        }
        Ok((device, id))
    }
}

fn format(client: &IAudioClient) -> Result<WAVEFORMATEXTENSIBLE> {
    // SAFETY: GetMixFormat returns a COM-allocated WAVEFORMATEX. The extended
    // channel mask is present only for an extensible format with cbSize >= 22.
    let (channels, mask) = unsafe {
        let mix = client.GetMixFormat()?;
        if mix.is_null() {
            return Err(E_FAIL.into());
        }
        let channels = (*mix).nChannels;
        let mask = if (*mix).wFormatTag == WAVE_FORMAT_EXTENSIBLE as u16 && (*mix).cbSize >= 22 {
            (*mix.cast::<WAVEFORMATEXTENSIBLE>()).dwChannelMask
        } else {
            0
        };
        CoTaskMemFree(Some(mix.cast()));
        (channels, mask)
    };
    if !(1..=32).contains(&channels) {
        return Err(E_FAIL.into());
    }
    Ok(WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: 16_000,
            nAvgBytesPerSec: 16_000 * u32::from(channels) * 4,
            nBlockAlign: channels * 4,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: mask,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    })
}

impl Recording {
    fn open(capture: &Capture) -> Result<Self> {
        let mut flags =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let flow = match capture.source {
            Input::Microphone => eCapture,
            Input::System => {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
                eRender
            }
        };
        // SAFETY: All interfaces belong to this worker's COM apartment. The
        // device mixer performs the shared-mode sample-rate conversion.
        unsafe {
            let devices = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (device, id) = endpoint(&devices, flow)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = format(&client)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                if capture.standby { 200_000 } else { 800_000 },
                0,
                &format.Format,
                None,
            )?;
            let reader = client.GetService()?;
            if capture.stopped() {
                return Err(E_FAIL.into());
            }
            // Install the consent bound before either device can queue audio.
            let capacity = client.GetBufferSize()?;
            let loopback = if capture.source == Input::System {
                let start = loopback::awake_ticks();
                capture.start_loopback(start, capacity);
                Some(loopback::Clock::new(start, capacity))
            } else {
                capture.start_microphone(capacity);
                None
            };
            client.Start()?;
            Ok(Self {
                loopback,
                devices,
                id,
                flow,
                reader,
                client,
                channels: format.Format.nChannels as usize,
            })
        }
    }

    fn next(&mut self, discard: bool) -> Result<Option<Vec<i16>>> {
        let mut clock = self.loopback.as_mut().filter(|_| !discard);
        if let Some(pcm) = clock.as_deref_mut().and_then(loopback::Clock::pending) {
            return Ok(Some(pcm));
        }
        // Sample before testing the queue so a preemption after an empty
        // read cannot cover newly arrived audio with generated silence.
        let now = clock.as_ref().map(|_| loopback::awake_ticks());
        // SAFETY: There is one reader on this worker. WASAPI owns frames of
        // interleaved float32 samples until the matching ReleaseBuffer call.
        // A silent packet may have a null data pointer.
        unsafe {
            if self.reader.GetNextPacketSize()? == 0 {
                return Ok(clock.zip(now).and_then(|(clock, now)| clock.idle(now)));
            }
            let (mut data, mut frames, mut flags) = (ptr::null_mut(), 0, 0);
            let mut position = 0;
            self.reader.GetBuffer(
                &mut data,
                &mut frames,
                &mut flags,
                None,
                clock.is_some().then_some(&raw mut position),
            )?;
            if frames == 0 {
                return Ok(None);
            }
            let result: Result<Vec<i16>> = if discard {
                Ok(Vec::new())
            } else if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                Ok(vec![0; frames as usize])
            } else if data.is_null() || !data.cast::<f32>().is_aligned() {
                Err(E_FAIL.into())
            } else {
                let samples =
                    slice::from_raw_parts(data.cast::<f32>(), frames as usize * self.channels);
                Ok(samples.chunks_exact(self.channels).map(mono).collect())
            };
            self.reader.ReleaseBuffer(frames)?;
            let samples = result?;
            if let Some(clock) = clock {
                let reliable = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0;
                // Sample awake time first. Preemption between the two
                // reads can only overestimate age, never advance a packet
                // past a concurrent consent snapshot.
                let awake = loopback::awake_ticks();
                return Ok(Some(clock.resume(
                    awake,
                    qpc_100ns()?,
                    reliable.then_some(position),
                    samples,
                )));
            }
            Ok(Some(samples))
        }
    }
}

impl audio::Stream for Recording {
    fn check_device(&mut self) -> std::result::Result<(), ()> {
        let (_, id) = endpoint(&self.devices, self.flow).map_err(|_| ())?;
        (id == self.id).then_some(()).ok_or(())
    }

    fn flush(&mut self) -> std::result::Result<(), ()> {
        while self.next(true).map_err(|_| ())?.is_some() {}
        Ok(())
    }

    fn packet(&mut self) -> std::result::Result<Option<Vec<i16>>, ()> {
        self.next(false).map_err(|_| ())
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        // SAFETY: Drop runs before the worker releases its COM apartment.
        let _ = unsafe { self.client.Stop() };
    }
}

pub(crate) fn record(capture: &Capture) -> std::result::Result<(), ()> {
    let _apartment = Apartment::new(COINIT_MULTITHREADED).map_err(|_| ())?;
    let mut stream = Recording::open(capture).map_err(|_| ())?;
    capture.listen(&mut stream)
}
