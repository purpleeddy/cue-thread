//! The PulseAudio protocol is also provided by PipeWire's pulse server.
use crate::audio::{self, Capture, Input, mono};
use libpulse_binding::{
    callbacks::ListResult,
    channelmap::Map,
    context::{self, Context},
    def::BufferAttr,
    mainloop::standard::Mainloop,
    operation, sample,
    stream::{self, PeekResult, Stream},
};
use std::{
    cell::RefCell,
    env,
    path::Path,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

fn server() -> Result<String, ()> {
    use std::os::unix::fs::MetadataExt;
    let socket = match env::var("PULSE_SERVER").ok().filter(|s| !s.is_empty()) {
        Some(value) => value,
        None => {
            let dir = env::var("PULSE_RUNTIME_PATH")
                .ok()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    env::var("XDG_RUNTIME_DIR")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("{s}/pulse"))
                })
                .or_else(|| {
                    let uid = std::fs::metadata("/proc/self").ok()?.uid();
                    Some(format!("/run/user/{uid}/pulse"))
                })
                .ok_or(())?;
            format!("{dir}/native")
        }
    };
    local_socket(&socket)
}

fn local_socket(address: &str) -> Result<String, ()> {
    // Never let a Pulse configuration redirect microphone or desktop audio
    // to a network server. Accept a single, explicit local socket only.
    let socket = address.strip_prefix("unix:").unwrap_or(address);
    if !Path::new(&socket).is_absolute() || socket.contains(char::is_whitespace) {
        return Err(());
    }
    Ok(format!("unix:{socket}"))
}

#[test]
fn accepts_only_a_single_local_audio_server() {
    for address in ["/local/socket", "unix:/local/socket"] {
        assert_eq!(local_socket(address).as_deref(), Ok("unix:/local/socket"));
    }
    for address in [
        "",
        "tcp:host",
        "unix:relative",
        "unix:/local/socket tcp:other",
        "/local\ntcp:host",
    ] {
        assert!(local_socket(address).is_err());
    }
}

struct Connection<'a> {
    context: Context,
    main: Mainloop,
    capture: &'a Capture,
}

impl Connection<'_> {
    fn poll(&mut self) -> Result<(), ()> {
        if self.main.iterate(false).is_success() && self.context.get_state().is_good() {
            Ok(())
        } else {
            Err(())
        }
    }

    fn wait(&mut self, ready: impl Fn(&Self) -> Result<bool, ()>) -> Result<(), ()> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready(self)? {
            if self.capture.stopped() || Instant::now() >= deadline {
                return Err(());
            }
            self.poll()?;
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    fn complete<T: ?Sized>(&mut self, mut op: operation::Operation<T>) -> Result<(), ()> {
        let result = self.wait(|_| match op.get_state() {
            operation::State::Running => Ok(false),
            operation::State::Done => Ok(true),
            operation::State::Cancelled => Err(()),
        });
        if result.is_err() && op.get_state() == operation::State::Running {
            op.cancel();
        }
        result
    }

    fn endpoint(&mut self) -> Result<Endpoint, ()> {
        let default = Rc::new(RefCell::new(None));
        let result = default.clone();
        let source = self.capture.source;
        let op = self.context.introspect().get_server_info(move |info| {
            *result.borrow_mut() = match source {
                Input::System => info.default_sink_name.as_deref().map(str::to_owned),
                Input::Microphone => info.default_source_name.as_deref().map(str::to_owned),
            };
        });
        self.complete(op)?;
        let default = default.take().ok_or(())?;
        let name = match source {
            Input::System => format!("{default}.monitor"),
            Input::Microphone => default.clone(),
        };
        let endpoint = Rc::new(RefCell::new(None));
        let result = endpoint.clone();
        let requested = name.clone();
        let op = self
            .context
            .introspect()
            .get_source_info_by_name(&name, move |item| {
                let ListResult::Item(info) = item else { return };
                if info.name.as_deref() == Some(&requested)
                    && audio::matches_pulse_source(
                        source,
                        &default,
                        &requested,
                        info.monitor_of_sink.is_some(),
                        info.monitor_of_sink_name.as_deref(),
                    )
                {
                    *result.borrow_mut() = Some(Endpoint {
                        name: requested.clone(),
                        index: info.index,
                        map: info.channel_map,
                        channels: info.sample_spec.channels,
                    });
                }
            });
        self.complete(op)?;
        endpoint.take().ok_or(())
    }
}

struct Endpoint {
    name: String,
    index: u32,
    channels: u8,
    map: Map,
}

struct Recording<'a> {
    stream: Stream,
    connection: Connection<'a>,
    device: Endpoint,
}

impl Recording<'_> {
    fn verify(&self) -> Result<(), ()> {
        if self.stream.get_state() != stream::State::Ready
            || self.stream.get_device_index() != Some(self.device.index)
            || self.stream.get_device_name().as_deref() != Some(&self.device.name)
        {
            return Err(());
        }
        Ok(())
    }
}

impl audio::Stream for Recording<'_> {
    fn check_device(&mut self) -> Result<(), ()> {
        self.verify()?;
        let current = self.connection.endpoint()?;
        if current.index != self.device.index || current.name != self.device.name {
            return Err(());
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ()> {
        self.verify()?;
        let finished = Rc::new(RefCell::new(false));
        let result = finished.clone();
        let op = self.stream.flush(Some(Box::new(move |success| {
            *result.borrow_mut() = success;
        })));
        self.connection.complete(op)?;
        if !finished.take() {
            return Err(());
        }
        while self.stream.readable_size().ok_or(())? != 0 {
            if self.connection.capture.stopped() {
                return Err(());
            }
            if matches!(self.stream.peek().map_err(|_| ())?, PeekResult::Empty) {
                break;
            }
            self.stream.discard().map_err(|_| ())?;
        }
        Ok(())
    }

    fn packet(&mut self) -> Result<Option<Vec<i16>>, ()> {
        self.connection.poll()?;
        self.verify()?;
        let frame_size = self.device.channels as usize * 4;
        let result = match self.stream.peek().map_err(|_| ())? {
            PeekResult::Empty => return Ok(None),
            PeekResult::Hole(size) => vec![0; size / frame_size],
            PeekResult::Data(data) => {
                if !data.len().is_multiple_of(frame_size) {
                    return Err(());
                }
                let mut frame = [0.; 32];
                data.chunks_exact(frame_size)
                    .map(|bytes| {
                        let samples = &mut frame[..self.device.channels as usize];
                        for (sample, bytes) in samples.iter_mut().zip(bytes.chunks_exact(4)) {
                            *sample = f32::from_le_bytes(bytes.try_into().unwrap());
                        }
                        mono(samples)
                    })
                    .collect()
            }
        };
        self.stream.discard().map_err(|_| ())?;
        Ok(Some(result))
    }
}

impl Drop for Recording<'_> {
    fn drop(&mut self) {
        let _ = self.stream.disconnect();
        self.connection.context.disconnect();
    }
}

pub(crate) fn record(capture: &Capture) -> Result<(), ()> {
    // libpulse-binding panics if the server disappears and creating an
    // operation such as flush returns null. Drop the entire connection on
    // this worker, report the device failure, and leave retries available.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record_stream(capture)))
        .unwrap_or(Err(()))
}

fn record_stream(capture: &Capture) -> Result<(), ()> {
    let main = Mainloop::new().ok_or(())?;
    let mut context = Context::new(&main, "CueThread").ok_or(())?;
    context
        .connect(Some(&server()?), context::FlagSet::NOAUTOSPAWN, None)
        .map_err(|_| ())?;
    let mut connection = Connection {
        main,
        context,
        capture,
    };
    connection.wait(|conn| Ok(conn.context.get_state() == context::State::Ready))?;
    if connection.context.is_local() != Some(true) {
        return Err(());
    }
    let device = connection.endpoint()?;
    if !(1..=32).contains(&device.channels) || capture.stopped() {
        return Err(());
    }
    let spec = sample::Spec {
        format: sample::Format::F32le,
        channels: device.channels,
        rate: 16_000,
    };
    let mut stream = Stream::new(
        &mut connection.context,
        "CueThread",
        &spec,
        Some(&device.map),
    )
    .ok_or(())?;
    let attr = BufferAttr {
        maxlength: u32::MAX,
        tlength: u32::MAX,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: u32::from(device.channels) * 4 * if capture.standby { 320 } else { 1280 },
    };
    stream
        .connect_record(
            Some(&device.name),
            Some(&attr),
            stream::FlagSet::ADJUST_LATENCY | stream::FlagSet::DONT_MOVE,
        )
        .map_err(|_| ())?;
    connection.wait(|_| match stream.get_state() {
        stream::State::Ready => Ok(true),
        stream::State::Creating => Ok(false),
        _ => Err(()),
    })?;
    let mut input = Recording {
        stream,
        connection,
        device,
    };
    input.verify()?;
    capture.listen(&mut input)
}
