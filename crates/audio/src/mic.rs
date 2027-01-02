//! The microphone: a real one in, our effects, and out through the render end of the virtual one. Its driver passes that on
//! to every app that records the virtual microphone, `SteelSeries Sonar - Microphone` or our own.
//!
//! Runs only while an app records, or during a test, so that Windows shows the microphone sign only when it is true.
//! Each render event asks for the next piece. Where the driver allows it, exclusive mode can use pieces as short as 3 ms.
use crate::{
    board::{soften, Queue},
    device::{self, Choice, Com, Device, Programs},
    engine::{alone, client, format, lock, quick, sane, started, Event, Priority, CONVERT, RATE},
    line::Line,
};
use rustysteel_common::{log, named};
use rustysteel_dsp::{
    studio,
    voice::{Mic as Chain, Plan},
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    core::{w, Interface, Result, HSTRING},
    Win32::{
        Foundation::WAIT_OBJECT_0,
        Media::Audio::{
            AudioCategory_Speech, AudioClientProperties, IAcousticEchoCancellationControl, IAudioCaptureClient, IAudioClient, IAudioClient2,
            IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMOPTIONS_RAW, WAVEFORMATEX,
        },
        System::Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, ResetEvent, WaitForSingleObject},
    },
};

/// Endpoint name of both ends of the virtual microphone
const PART: &str = "Microphone";

/// Name of the virtual microphone, both of the end that we play into and of the one that apps record
pub fn name() -> String {
    device::channel(PART)
}
/// Sonar writes into the virtual microphone too when an app records. Two voices at once would be no use to anybody.
const OTHER: &str = "SteelSeriesSonar.exe";
/// How often to look whether an app records, when Windows does not tell
const LOOK: Duration = Duration::from_millis(200);
/// The same when it does, in case it forgot to
const SURE: Duration = Duration::from_secs(2);
/// The same while the microphone runs, or cannot. Then only another device can be news.
const STEADY: Duration = Duration::from_secs(1);
/// Lengths of a piece when the virtual microphone is ours alone. The next one is for a PC that is too busy for the one before.
const PIECES: [Duration; 3] = [Duration::from_millis(3), Duration::from_millis(5), Duration::from_millis(10)];
/// So many pieces that came too late within `CALM` are too many.
const TOO_LATE: u32 = 3;
const CALM: Duration = Duration::from_secs(20);

/// Several late writes or empty queues within one window justify a longer period.
/// After the last exclusive period, stay shared across short breaks between calls.
struct Misses {
    since: Instant,
    count: u32,
}

impl Misses {
    fn new(since: Instant) -> Self {
        Self { since, count: 0 }
    }

    fn missed(&mut self, now: Instant, pace: usize) -> Option<usize> {
        if now.duration_since(self.since) > CALM {
            *self = Self::new(now);
        }
        self.count += 1;
        (self.count >= TOO_LATE && pace < PIECES.len()).then_some(pace + 1)
    }
}

/// Shared padding is often zero even on time. Compare elapsed time with the
/// frames the mixer took. Short intervals pay back delayed events.
#[derive(Default)]
struct Cushion {
    expected: Option<Instant>,
    since: Option<Instant>,
    gaps: u32,
}

impl Cushion {
    fn write(&mut self, now: Instant, size: usize, capacity: usize, queued: usize, line: &Line) -> usize {
        let normal = size.saturating_sub(queued);
        if capacity <= size {
            return normal;
        }
        if self.gaps < TOO_LATE {
            if now.duration_since(*self.since.get_or_insert(now)) > CALM {
                self.since = Some(now);
                self.expected = None;
                self.gaps = 0;
            }
            let expected = self
                .expected
                .map_or(now, |last| last + Duration::from_secs_f64(normal as f64 / RATE as f64));
            // Count at most one missing period per observation, even after a long stall.
            if queued == 0 && now.duration_since(expected) >= Duration::from_secs_f64(size as f64 / RATE as f64) {
                self.gaps += 1;
                self.expected = Some(now);
            } else {
                self.expected = Some(expected.min(now));
            }
        }
        if self.gaps < TOO_LATE {
            return normal;
        }
        // Stay raised until reopen. Refill one period as usual, then use only
        // surplus input, including after a later stall drains both periods.
        (2 * size).min(capacity).saturating_sub(queued).min(size.max(line.transferable()))
    }
}

/// Longest test recording in seconds
const TAPE: usize = 10;
/// Frames queued for hearing yourself
const LEAD: usize = 960;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Test {
    #[default]
    Idle,
    Recording,
    Playing,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// The microphone in use now
    pub input: Option<String>,
    /// Why it does not work
    pub problem: Option<String>,
    /// Windows declined our choice of playback device for echo cancellation.
    pub echo_reference_failed: bool,
    pub test: Test,
    /// Seconds of sound that can be played back
    pub recorded: f32,
    /// Times that sound was missing, and that a piece was handed over too late
    pub gaps: u32,
    pub late: u32,
}

#[derive(Default)]
struct Tape {
    samples: Vec<f32>,
    input: Option<String>,
    changed: bool,
    one_input: bool,
}

impl Tape {
    fn append(&mut self, input: &str, x: &[f32]) -> bool {
        if let Some(previous) = &self.input {
            if self.one_input && previous != input {
                self.changed = true;
                return true;
            }
        } else {
            self.input = Some(input.to_owned());
        }
        let room = self.samples.capacity() - self.samples.len();
        self.samples.extend_from_slice(&x[..x.len().min(room)]);
        self.samples.len() == self.samples.capacity()
    }
}

fn next_play_token(current: &AtomicUsize) -> usize {
    let mut old = current.load(Relaxed);
    loop {
        let token = (old & !1).wrapping_add(3);
        match current.compare_exchange_weak(old, token, Relaxed, Relaxed) {
            Ok(_) => return token,
            Err(actual) => old = actual,
        }
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Ends the current session only
    reopen: AtomicBool,
    plan: Mutex<Option<Plan>>,
    fresh: AtomicBool,
    /// Run all the time, even while Sonar does. Only for measuring.
    beside: AtomicBool,
    inputs: Mutex<Choice>,
    outputs: Mutex<Choice>,
    /// Hear yourself
    listen: AtomicBool,
    /// Go past the effects that Windows and the maker of the microphone put on it
    raw: AtomicBool,
    echo_reference_failed: AtomicBool,
    compatibility: AtomicBool,
    /// f32 bits: what the slider of the virtual microphone does to the sound, or NaN when unknown, see `Volume`
    gain: AtomicU32,
    /// An app records
    recorded: AtomicBool,
    /// One has started to. Its end of the driver lags 25 ms behind when ours was running already, until we start anew.
    rewire: AtomicBool,
    /// Place in `PIECES`
    pace: AtomicUsize,
    recording: AtomicBool,
    /// Odd while playing. The generation prevents an old playback from stopping a newer one.
    play_token: AtomicUsize,
    /// The test recording. Only ever in memory.
    tape: Mutex<Tape>,
    taped: AtomicUsize,
    /// How often the microphone itself was too loud in it, see `studio::cut_off`
    cut_off: AtomicUsize,
    input: Mutex<Option<String>>,
    problem: Mutex<Option<String>>,
    gaps: AtomicU32,
    late: AtomicU32,
    /// f32 bits, see `engine::Shared`
    peak: AtomicU32,
    /// Sounds of the soundboard for whoever listens to the microphone
    board: Queue,
}

/// Runs until dropped.
pub struct Mic {
    shared: Arc<Shared>,
    supervisor: Option<JoinHandle<()>>,
}

impl Mic {
    /// `outputs` are for the tests.
    pub fn start(plan: Plan, inputs: Choice, outputs: Choice) -> Self {
        Self::start_with_mode(plan, inputs, outputs, false)
    }

    pub fn start_with_mode(plan: Plan, inputs: Choice, outputs: Choice, compatibility: bool) -> Self {
        let shared = Arc::new(Shared {
            compatibility: AtomicBool::new(compatibility),
            plan: Mutex::new(Some(plan)),
            inputs: Mutex::new(inputs),
            outputs: Mutex::new(outputs),
            ..Shared::default()
        });
        let s = shared.clone();
        Self {
            shared,
            supervisor: Some(named("microphone", move || supervise(&s))),
        }
    }

    /// Makes the supervisor look now.
    fn wake(&self) {
        if let Some(t) = &self.supervisor {
            t.thread().unpark();
        }
    }

    pub fn set(&self, plan: Plan) {
        *lock(&self.shared.plan) = Some(plan);
        self.shared.fresh.store(true, Relaxed);
        self.wake();
    }

    /// Only for measuring: an app hears the voice twice.
    pub fn run_beside_sonar(&self) {
        self.shared.beside.store(true, Relaxed);
        self.wake();
    }

    pub fn set_devices(&self, inputs: Choice, outputs: Choice) {
        *lock(&self.shared.inputs) = inputs;
        *lock(&self.shared.outputs) = outputs;
        self.wake();
    }

    /// Go past the effects of Windows and of the maker: sooner, but the noise that they take out stays in.
    pub fn raw(&self, on: bool) {
        self.shared.raw.store(on, Relaxed);
        self.wake();
    }

    pub fn compatibility(&self, on: bool) {
        if self.shared.compatibility.swap(on, Relaxed) != on {
            self.shared.pace.store(0, Relaxed);
            self.wake();
        }
    }

    /// Hear yourself, on the output device.
    pub fn listen(&self, on: bool) {
        self.shared.listen.store(on, Relaxed);
        self.wake();
    }

    pub fn listening(&self) -> bool {
        self.shared.listen.load(Relaxed)
    }

    /// Starts or stops the test recording, or plays it.
    pub fn test(&self, what: Test) {
        let s = &self.shared;
        s.recording.store(false, Relaxed);
        s.play_token.fetch_and(!1, Relaxed);
        match what {
            Test::Idle => {}
            Test::Recording => {
                self.record_test(false);
            }
            Test::Playing => {
                self.play_sample(lock(&s.tape).samples.clone());
            }
        }
    }

    /// For analysis the captured voice must come from one physical microphone.
    pub fn record_tuning(&self) {
        self.record_test(true);
    }

    fn record_test(&self, one_input: bool) {
        let s = &self.shared;
        s.recording.store(false, Relaxed);
        s.play_token.fetch_and(!1, Relaxed);
        let mut tape = lock(&s.tape);
        *tape = Tape {
            samples: Vec::with_capacity(TAPE * RATE as usize),
            one_input,
            ..Tape::default()
        };
        s.taped.store(0, Relaxed);
        s.cut_off.store(0, Relaxed);
        s.recording.store(true, Relaxed);
        self.wake();
    }

    /// Whether the microphone was too loud for its own electronics in the last recording
    pub fn cut_off(&self) -> bool {
        self.shared.cut_off.load(Relaxed) > studio::CUT
    }

    /// Listen to a supplied test sample only on the output device, never the virtual microphone.
    pub fn play_sample(&self, samples: Vec<f32>) {
        let s = self.shared.clone();
        let token = next_play_token(&s.play_token);
        named("microphone test", move || {
            if let Err(e) = play(&s, token, &samples) {
                log!("microphone test: {e}");
            }
            let _ = s.play_token.compare_exchange(token, token & !1, Relaxed, Relaxed);
        });
    }

    /// Hand the tuning recording over to the review. It is never written to disk.
    pub fn take_tuning_tape(&self) -> std::io::Result<(String, Vec<f32>)> {
        let tape = std::mem::take(&mut *lock(&self.shared.tape));
        self.shared.taped.store(0, Relaxed);
        if tape.changed {
            return Err(std::io::Error::other("The microphone changed during tuning. Please tune again."));
        }
        let input = tape.input.ok_or_else(|| std::io::Error::other("No microphone was recorded."))?;
        Ok((input, tape.samples))
    }

    /// Sounds for this microphone. They only get anywhere while it is `used`.
    pub fn board(&self) -> &Queue {
        &self.shared.board
    }

    /// A program records from it, or the user tests it.
    pub fn used(&self) -> bool {
        lock(&self.shared.input).is_some()
    }

    pub fn stats(&self) -> Stats {
        let s = &self.shared;
        Stats {
            input: lock(&s.input).clone(),
            problem: lock(&s.problem).clone(),
            echo_reference_failed: s.echo_reference_failed.load(Relaxed),
            test: match (s.recording.load(Relaxed), s.play_token.load(Relaxed) & 1 != 0) {
                (true, _) => Test::Recording,
                (_, true) => Test::Playing,
                _ => Test::Idle,
            },
            recorded: s.taped.load(Relaxed) as f32 / RATE as f32,
            gaps: s.gaps.load(Relaxed),
            late: s.late.load(Relaxed),
        }
    }

    /// Loudest sample since the last look, after the effects
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.swap(0, Relaxed))
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        self.shared.play_token.fetch_and(!1, Relaxed);
        if let Some(t) = self.supervisor.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

/// What one session works with.
#[derive(Clone, PartialEq)]
struct Setup {
    input: Device,
    /// Render end of the virtual microphone
    wire: Device,
    /// Where to hear yourself
    monitor: Option<String>,
    /// Output device whose sound is to be taken out of the voice
    echo: Option<String>,
    raw: bool,
    compatibility: bool,
}

impl Setup {
    /// `None` while nobody needs the microphone. `known` is the end that apps record from, kept by the caller until
    /// the devices change: it also tells when an app starts to record.
    fn find(shared: &Shared, known: &mut Option<Programs>) -> std::result::Result<Option<Self>, String> {
        let text = |e: windows::core::Error| e.to_string();
        let ends = |all: &[Device]| all.iter().find(|d| d.part() == Some(PART)).cloned();
        let me = std::process::id();
        let listen = shared.listen.load(Relaxed);
        let used = listen || shared.recording.load(Relaxed) || shared.beside.load(Relaxed);
        let programs = match known {
            Some(k) => k,
            None => {
                let input = ends(&device::inputs().map_err(text)?).ok_or("the virtual microphone is not there")?;
                known.insert(Programs::watched(&input.id).map_err(text)?)
            }
        };
        // An error means that it has gone, so look for it again next time.
        let apps = programs.list().map_err(|e| {
            *known = None;
            text(e)
        })?;
        let recorded = apps.iter().any(|(pid, active)| *active && *pid != me);
        if recorded && !shared.recorded.swap(recorded, Relaxed) {
            shared.rewire.store(true, Relaxed);
        }
        shared.recorded.store(recorded, Relaxed);
        if !used && !recorded {
            return Ok(None);
        }
        let inputs = device::inputs().map_err(text)?;
        let outputs = device::list().map_err(text)?;
        let wire = ends(&outputs).ok_or("the virtual microphone is not there")?;
        let other = |(pid, _): &(u32, bool)| device::program(*pid).is_some_and(|p| p.eq_ignore_ascii_case(OTHER));
        if !shared.beside.load(Relaxed) && device::sessions(&wire.id).map_err(text)?.iter().any(other) {
            return Err("SteelSeries GG is still running the microphone".into());
        }
        let input = device::pick(&inputs, &lock(&shared.inputs)).ok_or("no microphone found")?.clone();
        let output = device::pick(&outputs, &lock(&shared.outputs)).map(|d| d.id.clone());
        let echo = lock(&shared.plan).as_ref().is_some_and(|p| p.echo);
        Ok(Some(Self {
            input,
            wire,
            monitor: output.clone().filter(|_| listen),
            echo: output.filter(|_| echo),
            // Windows takes out the echo with one of those effects.
            raw: shared.raw.load(Relaxed) && !echo,
            compatibility: shared.compatibility.load(Relaxed),
        }))
    }
}

/// Keeps the microphone open for a moment after an app has stopped, because many stop and start again at once, and opening it
/// takes a part of the first word.
#[derive(Default)]
struct Linger(Option<Instant>);

impl Linger {
    /// How long to go on without anybody who needs it, or `None` when that is over
    fn on(&mut self, needed: bool, now: Instant) -> Option<Duration> {
        if needed {
            self.0 = None;
            return Some(STEADY);
        }
        let since = *self.0.get_or_insert(now);
        Some(STEADY.saturating_sub(now - since)).filter(|left| !left.is_zero())
    }
}

/// The stable pace belongs to the physical-input / virtual-render route, not to all future devices.
#[derive(Default)]
struct PaceRoute(Option<(String, String)>);

impl PaceRoute {
    fn select(&mut self, input: &str, wire: &str, pace: &AtomicUsize) {
        if self.0.as_ref().is_none_or(|(old_input, old_wire)| old_input != input || old_wire != wire) {
            self.0 = Some((input.into(), wire.into()));
            pace.store(0, Relaxed);
        }
    }
}

/// Starts a session when somebody needs the microphone, and ends it after that.
fn supervise(shared: &Arc<Shared>) {
    let _com = match Com::new() {
        Ok(c) => c,
        Err(e) => return log!("microphone: {e}"),
    };
    let mut session: Option<(Setup, JoinHandle<Result<()>>)> = None;
    let mut pace_route = PaceRoute::default();
    // Without it the device is opened anew each time.
    let mut watch = device::Watch::new().map_err(|e| log!("microphone: {e}")).ok();
    let mut known = None;
    let mut linger = Linger::default();
    let mut volume = Volume::default();
    let mut said = None;
    let mut wait = Instant::now();
    let mut shown = wait;
    let mut delay = LOOK;
    while !shared.stop.load(Relaxed) {
        if watch.as_mut().is_none_or(device::Watch::changed) {
            known = None; // a device that was taken out and came back may not say that this is the old one
        }
        let (mut wanted, mut problem) = match Setup::find(shared, &mut known) {
            Ok(s) => (s, None),
            Err(e) => (None, Some(e)),
        };
        let ended = session.as_ref().is_some_and(|(_, t)| t.is_finished());
        // Before the session starts, or somebody who has muted it would be heard for a moment.
        if let Some(wire) = wanted.as_ref().or(session.as_ref().map(|(s, _)| s)).map(|s| &s.wire) {
            match volume.read(&wire.id) {
                Ok(gain) => shared.gain.store(gain.to_bits(), Relaxed),
                Err(e) => {
                    // It may be muted by now, so silence until it is known again.
                    shared.gain.store(f32::NAN.to_bits(), Relaxed);
                    volume = Volume::default();
                    problem = problem.or(Some(e.to_string()));
                }
            }
        }
        let mut pause = STEADY;
        if let Some((setup, _)) = session.as_ref().filter(|_| !ended) {
            let left = linger.on(wanted.is_some(), Instant::now());
            // Whoever stops hearing himself wants that at once.
            if let (None, None, None, Some(left)) = (&wanted, &problem, &setup.monitor, left) {
                wanted = Some(setup.clone());
                pause = left;
            }
        }
        if ended || session.as_ref().map(|(s, _)| s) != wanted.as_ref() {
            let again = session.is_some();
            if let Some((_, t)) = session.take() {
                shared.reopen.store(true, Relaxed);
                match t.join() {
                    Ok(Ok(())) => delay = LOOK,
                    Ok(Err(e)) => {
                        problem = Some(e.to_string());
                        // A device that keeps failing is tried less and less often.
                        wait = Instant::now() + delay;
                        delay = (delay * 2).min(Duration::from_secs(5));
                    }
                    Err(_) => problem = Some("the microphone thread crashed".into()),
                }
                shared.echo_reference_failed.store(false, Relaxed);
                *lock(&shared.input) = None;
            }
            shared.reopen.store(false, Relaxed);
            if let Some(setup) = wanted.filter(|_| problem.is_none() && Instant::now() >= wait) {
                log!("microphone: {} ({})", setup.input.name, setup.input.adapter);
                if !again {
                    // Nobody listened to what is still in there. A sound that plays goes on when only the settings are new.
                    shared.board.clear();
                }
                // The old thread is joined before changing its pace; other setups on the same route keep it.
                pace_route.select(&setup.input.id, &setup.wire.id, &shared.pace);
                *lock(&shared.input) = Some(setup.input.id.clone());
                let (s, now) = (shared.clone(), setup.clone());
                session = Some((setup, named("microphone voice", move || run(&s, &now))));
            }
        }
        // A test cannot go on, and must not start by itself later. The reason stays for a while, or nobody would see it.
        if problem.is_some() && shared.recording.swap(false, Relaxed) {
            shown = Instant::now() + Duration::from_secs(5);
        }
        if problem != said && (problem.is_some() || session.is_some() || Instant::now() >= shown) {
            if let Some(p) = &problem {
                log!("microphone: {p}");
            }
            *lock(&shared.problem) = problem.clone();
            said = problem;
        }
        if session.is_none() {
            linger = Linger::default();
            pause = if wait > Instant::now() {
                wait - Instant::now()
            } else if said.is_some() {
                STEADY
            } else if known.as_ref().is_some_and(Programs::wakes) {
                SURE
            } else {
                LOOK
            };
        }
        // Whoever changes something wakes this thread, and so does an app that starts or stops to record.
        std::thread::park_timeout(pause);
    }
    if let Some((_, t)) = session {
        shared.reopen.store(true, Relaxed);
        let _ = t.join();
    }
}

/// The real microphone.
struct Capture {
    client: IAudioClient,
    packets: IAudioCaptureClient,
    channels: usize,
    mono: Vec<[f32; 1]>,
    splice: Splice,
    /// Counts `studio::cut_off` in what comes in, when there is a recording
    cut_off: Option<usize>,
}

impl Capture {
    fn new(id: &str, echo: Option<&str>, raw: bool) -> Result<Self> {
        let open = || -> Result<IAudioClient> {
            let c = client(id)?;
            if raw {
                let p = AudioClientProperties {
                    cbSize: size_of::<AudioClientProperties>() as u32,
                    Options: AUDCLNT_STREAMOPTIONS_RAW,
                    ..Default::default()
                };
                // SAFETY: as below. A driver that cannot do it goes on as usual.
                let _ = unsafe { c.cast::<IAudioClient2>()?.SetClientProperties(&p) };
            }
            if echo.is_some() {
                // Windows 11 takes echo out of streams for speech, at the full 48 kHz, and steady noise with it. The other
                // kind of stream that has this, for communication, may turn all other sound down.
                let p = AudioClientProperties {
                    cbSize: size_of::<AudioClientProperties>() as u32,
                    eCategory: AudioCategory_Speech,
                    ..Default::default()
                };
                // SAFETY: the properties live through the call, and the client is not initialised yet.
                unsafe { c.cast::<IAudioClient2>()?.SetClientProperties(&p)? };
            }
            Ok(c)
        };
        let mut c = open()?;
        let fits = |f: &WAVEFORMATEX| f.nSamplesPerSec == RATE && f.wBitsPerSample == 32;
        let channels = match quick(&c, 0, fits) {
            Ok(Some(n)) => n,
            _ => {
                // Another sample rate, or a driver without short periods: let Windows convert.
                c = open()?;
                // SAFETY: the format lives through the call.
                unsafe { c.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT, 0, 0, &format(2).Format, None)? };
                2
            }
        };
        // SAFETY: the client is initialised.
        let packets = unsafe { c.GetService()? };
        Ok(Self {
            client: c,
            packets,
            channels,
            mono: Vec::with_capacity(4800),
            splice: Splice::default(),
            cut_off: None,
        })
    }

    /// Gives every packet that has arrived to `chain`, and what comes out of that to `out`.
    fn read(&mut self, chain: &mut Chain, health: &mut Health, out: &mut Out<'_>) -> Result<()> {
        // SAFETY: the packet has `frames` frames in the format from `new`, and is not used after its release.
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.packets.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                self.mono.clear();
                let n = (frames as usize).min(self.mono.capacity());
                let broken = |data: *mut u8| !sane(std::slice::from_raw_parts(data as *const [f32; 1], n * self.channels));
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() || broken(data) {
                    self.mono.resize(n, [0.0]);
                } else {
                    let x = std::slice::from_raw_parts(data as *const f32, n * self.channels);
                    // Microphones often use only one of two channels, or both for the same. The mean would be too quiet
                    // in the first case, so the first channel counts, as in Sonar.
                    first_channel(&mut self.mono, x, self.channels);
                }
                self.packets.ReleaseBuffer(frames)?;
                let truncated = frames as usize - n;
                health.packet(flags, &self.mono, truncated);
                if let Some(n) = &mut self.cut_off {
                    *n += studio::cut_off(self.mono.as_flattened());
                }
                self.splice.packet(
                    &mut self.mono,
                    flags & windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
                    truncated > 0,
                );
                out.packet(chain, &self.mono);
            }
        }
        Ok(())
    }
}

/// A stream that plays one channel of sound on all channels of a device.
struct Player {
    client: IAudioClient,
    buffer: IAudioRenderClient,
    channels: usize,
    size: usize,
    /// Has the device to itself, see `alone`.
    alone: bool,
}

impl Player {
    fn alone(id: &str, piece: Duration) -> Result<Self> {
        let (c, size) = alone(id, piece)?;
        // SAFETY: the client is initialised.
        let buffer = unsafe { c.GetService()? };
        Ok(Self {
            buffer,
            size,
            client: c,
            channels: 2,
            alone: true,
        })
    }

    /// `real` is for a device that somebody hears, see `started`.
    fn new(id: &str, flags: u32, real: bool) -> Result<Self> {
        // One that is silent now counts too: a stream with a short period next to it would freeze the volume of the device.
        // The shared virtual microphone uses the default period returned by GetDevicePeriod below.
        let alone = real && device::sessions(id).is_ok_and(|s| s.is_empty());
        let fits = |f: &WAVEFORMATEX| alone && f.nSamplesPerSec == RATE && f.wBitsPerSample == 32;
        let (c, channels) = match started(id, real, |c| quick(c, flags, fits)) {
            Ok((c, Some(n))) => (c, n),
            // SAFETY: the format lives through the call.
            _ => started(id, real, |c| unsafe {
                c.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT | flags, 0, 0, &format(2).Format, None)?;
                Ok(2)
            })?,
        };
        // SAFETY: the client is initialised.
        unsafe {
            Ok(Self {
                buffer: c.GetService()?,
                size: c.GetBufferSize()? as usize,
                client: c,
                channels,
                alone: false,
            })
        }
    }

    fn queued(&self) -> Result<usize> {
        if self.alone {
            return Ok(0); // it always takes a whole buffer
        }
        // SAFETY: the client is initialised.
        Ok(unsafe { self.client.GetCurrentPadding()? } as usize)
    }

    fn write(&self, sound: &[f32]) -> Result<()> {
        if sound.is_empty() {
            return Ok(());
        }
        // SAFETY: the buffer has as many frames as asked for, and is not used after its release.
        unsafe {
            let b = self.buffer.GetBuffer(sound.len() as u32)?;
            if self.alone {
                let b = std::slice::from_raw_parts_mut(b, sound.len() * 6);
                pcm24(b, sound);
                return self.buffer.ReleaseBuffer(sound.len() as u32, 0);
            }
            let b = std::slice::from_raw_parts_mut(b as *mut f32, sound.len() * self.channels);
            spread(b, sound, self.channels);
            self.buffer.ReleaseBuffer(sound.len() as u32, 0)
        }
    }

    fn start(&self) -> Result<()> {
        // SAFETY: the client is initialised.
        unsafe { self.client.Start() }
    }
}

/// A capture discontinuity may splice two unrelated samples without ever emptying the queue.
/// Fade from the last good sample over 2 ms; no samples are held or added, and ordinary packets
/// remain bit-for-bit unchanged. Very short packets complete the fade in the following packet.
#[derive(Default)]
struct Splice {
    last: Option<f32>,
    from: f32,
    left: usize,
    truncated: bool,
}
impl Splice {
    const FRAMES: usize = 96;

    fn packet(&mut self, mono: &mut [[f32; 1]], discontinuity: bool, truncated: bool) {
        if mono.is_empty() {
            self.truncated |= truncated;
            return;
        }
        // Truncating the preceding packet drops its tail before this packet arrives.
        let missing_tail = std::mem::replace(&mut self.truncated, truncated);
        if discontinuity || missing_tail {
            if let Some(last) = self.last {
                self.from = last;
                self.left = Self::FRAMES;
            }
        }
        let count = self.left.min(mono.len());
        for [v] in &mut mono[..count] {
            let old = self.left as f32 / Self::FRAMES as f32;
            *v = self.from * old + *v * (1.0 - old);
            self.left -= 1;
        }
        self.last = mono.last().map(|v| v[0]);
    }
}
fn first_channel(mono: &mut Vec<[f32; 1]>, x: &[f32], channels: usize) {
    mono.extend(x.chunks_exact(channels).map(|x| [x[0]]));
}

fn pcm24(b: &mut [u8], sound: &[f32]) {
    for (o, x) in b.as_chunks_mut::<6>().0.iter_mut().zip(sound) {
        let [x, y, z, _] = ((x.clamp(-1.0, 1.0) * 8_388_607.0) as i32).to_le_bytes();
        *o = [x, y, z, x, y, z];
    }
}

fn spread(b: &mut [f32], sound: &[f32], channels: usize) {
    for (o, x) in b.chunks_exact_mut(channels).zip(sound) {
        o.fill(0.0);
        o[..channels.min(2)].fill(*x);
    }
}

#[cfg(test)]
#[path = "sonar_lab.rs"]
mod sonar_lab;

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: stopping is allowed in any state.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Sound that came in, on its way to all the places that want it.
struct Out<'a> {
    shared: &'a Shared,
    input: &'a str,
    line: Line,
    monitor: Option<(Player, Line)>,
    /// Frames since the last piece was handed over
    new: usize,
}

impl Out<'_> {
    /// Takes one packet of the microphone through `chain`. The effects and the soundboard hand it on in pieces, but the
    /// queues have to last until the next whole packet.
    fn packet(&mut self, chain: &mut Chain, mono: &[[f32; 1]]) {
        let before = self.new;
        chain.process(mono, |x| self.put(x.as_flattened()));
        let frames = self.new - before;
        self.line.note_arrival(frames);
        if let Some((_, line)) = &mut self.monitor {
            line.note_arrival(frames);
        }
    }

    /// Takes the voice, and adds the soundboard to it. The recording is of the voice alone.
    fn put(&mut self, x: &[f32]) {
        self.tape(x);
        if !self.shared.board.busy() {
            return self.pass(x);
        }
        let mut both = [[0.0; 1]; 256];
        for x in x.chunks(both.len()) {
            let both = &mut both[..x.len()];
            both.as_flattened_mut().copy_from_slice(x);
            self.shared.board.mix(both);
            both.iter_mut().for_each(|v| v[0] = soften(v[0]));
            self.pass(both.as_flattened());
        }
    }

    fn pass(&mut self, x: &[f32]) {
        self.line.put(x);
        self.new += x.len();
        let top = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        self.shared.peak.fetch_max(top.to_bits(), Relaxed);
        if let Some((_, line)) = &mut self.monitor {
            line.put(x);
        }
    }

    fn tape(&self, x: &[f32]) {
        if self.shared.recording.load(Relaxed) {
            // Only starting a new recording holds this lock, and that throws the old sound away anyway.
            if let Ok(mut tape) = self.shared.tape.try_lock() {
                let done = tape.append(self.input, x);
                self.shared.taped.store(tape.samples.len(), Relaxed);
                if done {
                    self.shared.recording.store(false, Relaxed);
                }
            }
        }
    }
}

/// The slider and the mute button of the virtual microphone. The mixer of Windows does what they say, so whoever goes past it
/// has to do that. Windows can take long to answer, so this is not for the thread that makes the sound.
#[derive(Default)]
struct Volume(Option<(String, device::Slider)>);

impl Volume {
    /// Factor for the sound. Windows wakes this thread when it changes. COM must be ready.
    fn read(&mut self, id: &str) -> Result<f32> {
        if self.0.as_ref().is_none_or(|(known, _)| known != id) {
            self.0 = Some((id.into(), device::Slider::new(id)?));
        }
        let (_, slider) = self.0.as_ref().expect("just made");
        Ok(10f32.powf(slider.volume()?.1 / 20.0))
    }
}

/// Goes to a new volume within the piece, so that nothing clicks.
fn fade(piece: &mut [f32], from: f32, to: f32) {
    let step = (to - from) / piece.len().max(1) as f32;
    for (i, x) in piece.iter_mut().enumerate() {
        *x *= if step == 0.0 { to } else { from + step * (i + 1) as f32 };
    }
}

/// Unknown endpoint volume must not pass even one piece at the last known gain. A regular mute/slider change still ramps.
fn wire_gain(piece: &mut [f32], gain: &mut f32, to: f32) {
    if !to.is_finite() {
        piece.fill(0.0);
        *gain = 0.0;
    } else {
        let from = if gain.is_finite() { *gain } else { 0.0 };
        fade(piece, from, to);
        *gain = to;
    }
}

/// The way into the virtual microphone, with silence in it for the start.
struct Wire {
    player: Player,
    /// How often it takes sound, and how many frames
    period: Duration,
    size: usize,
}

impl Wire {
    // Steam can accept a packed 24-bit stream yet produce noise on its 16-bit capture
    // endpoint. Keep it on the shared mixer, including when measuring latency.
    fn exclusive(wire: &Device, pace: usize, compatibility: bool) -> Option<Duration> {
        PIECES.get(pace).copied().filter(|_| wire.is_sonar() && !compatibility)
    }

    fn open(shared: &Shared, setup: &Setup, event: &Event) -> Result<Self> {
        // Whoever plays there now would be thrown out. What this app played there a moment ago may still be on the list.
        let me = std::process::id();
        let id = &setup.wire.id;
        let free = || device::sessions(id).is_ok_and(|s| !s.iter().any(|(pid, active)| *active && *pid != me));
        let ours = Self::exclusive(&setup.wire, shared.pace.load(Relaxed), setup.compatibility).filter(|_| shared.beside.load(Relaxed) || free());
        let player = match ours.and_then(|p| Player::alone(id, p).ok()) {
            Some(p) => p,
            None => Player::new(id, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, false)?,
        };
        // SAFETY: the client is initialised, and the event lives as long as its user, see `run`.
        let usual = unsafe {
            player.client.SetEventHandle(event.0)?;
            let mut period = 0;
            player.client.GetDevicePeriod(Some(&mut period), None)?;
            Duration::from_nanos(period as u64 * 100)
        };
        let whole = (usual.as_secs_f64() * RATE as f64).round() as usize;
        let size = if player.alone { player.size } else { whole.min(player.size) };
        let period = if player.alone {
            Duration::from_secs_f64(size as f64 / RATE as f64)
        } else {
            usual
        };
        player.write(&vec![0.0; size])?;
        Ok(Self { player, period, size })
    }
}

/// Counters on the audio thread only. Do not retain samples or log in the packet loop.
#[derive(Default, Debug)]
struct Health {
    packets: u64,
    first_discontinuity: bool,
    discontinuities: u64,
    truncated_frames: u64,
    near_full_scale: u64,
    opens: u32,
    last_exclusive: bool,
    last_frames: usize,
    pro_audio: bool,
    dry: u64,
    missed: u64,
    late: u64,
    // Observations, not underrun counts: the shared event may already have been delayed.
    shared_wake_intervals: u64,
    shared_max_wake_us: u64,
    shared_wake_ge_1_5_nominal_periods: u64,
    shared_raised: u32,
}

impl Health {
    fn shared_write(&mut self, cushion: &mut Cushion, now: Instant, size: usize, capacity: usize, queued: usize, line: &Line) -> usize {
        let before = cushion.gaps;
        let frames = cushion.write(now, size, capacity, queued, line);
        // Count the change of target even if Line cannot spare the extra sound yet.
        if before < TOO_LATE && cushion.gaps == TOO_LATE {
            self.shared_raised += 1;
        }
        frames
    }

    fn packet(&mut self, flags: u32, mono: &[[f32; 1]], truncated: usize) {
        use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY;
        if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
            if self.packets == 0 {
                self.first_discontinuity = true;
            } else {
                self.discontinuities += 1;
            }
        }
        self.packets += 1;
        self.truncated_frames += truncated as u64;
        self.near_full_scale += mono.iter().map(|v| u32::from(v[0].abs() >= 0.999)).sum::<u32>() as u64;
    }

    fn shared_wake(&mut self, previous: &mut Option<Instant>, woke: Instant, nominal: Duration) {
        let Some(previous) = previous.replace(woke) else { return };
        let elapsed = woke.duration_since(previous);
        self.shared_wake_intervals += 1;
        self.shared_max_wake_us = self.shared_max_wake_us.max(elapsed.as_micros().min(u64::MAX as u128) as u64);
        // One skipped wake gives roughly two periods, not exactly two (jitter).
        if !nominal.is_zero() && elapsed >= nominal.saturating_add(nominal / 2) {
            self.shared_wake_ge_1_5_nominal_periods += 1;
        }
    }

    fn opened(&mut self, exclusive: bool, frames: usize) {
        self.opens += 1;
        self.last_exclusive = exclusive;
        self.last_frames = frames;
    }
}

// An endpoint can support AEC without letting us choose its reference.
// Failure here does not prevent recording and must not change the preset.
fn echo_reference(shared: &Shared, result: Result<()>) {
    shared.echo_reference_failed.store(result.is_err(), Relaxed);
    if let Err(e) = result {
        log!("microphone: could not select the echo cancellation reference: {e}");
    }
}

fn run(shared: &Shared, setup: &Setup) -> Result<()> {
    let mut health = Health::default();
    let result = run_session(shared, setup, &mut health);
    log!("microphone session: {health:?}");
    result
}

/// One session, on its own thread. Ends without an error only when asked to.
fn run_session(shared: &Shared, setup: &Setup, health: &mut Health) -> Result<()> {
    let _com = Com::new()?;
    let mut task = 0;
    // SAFETY: `task` lives through the call. Without the priority sound still works, just less safely.
    let _priority = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok().map(Priority);
    health.pro_audio = _priority.is_some();
    // In this order, so that a plan that comes in between counts as fresh.
    shared.fresh.store(false, Relaxed);
    let plan = lock(&shared.plan).clone();
    let Some(plan) = plan else { return Ok(()) };
    let mut chain = Chain::new(&plan);
    let mut capture = Capture::new(&setup.input.id, setup.echo.as_deref(), setup.raw)?;
    if let Some(output) = &setup.echo {
        // SAFETY: the capture client is initialised and the string lives through the call.
        let result = unsafe {
            capture
                .client
                .GetService::<IAcousticEchoCancellationControl>()
                .and_then(|a| a.SetEchoCancellationRenderEndpoint(&HSTRING::from(output)))
        };
        echo_reference(shared, result);
    }
    shared.rewire.store(false, Relaxed);
    // SAFETY: plain call. The event is declared before the player and so goes after it.
    let event = Event(unsafe { CreateEventW(None, false, false, None)? });
    let Wire {
        player: mut wire,
        mut period,
        mut size,
    } = Wire::open(shared, setup, &event)?;
    health.opened(wire.alone, size);
    let monitor = match &setup.monitor {
        Some(id) => {
            let p = Player::new(id, 0, true)?;
            p.write(&[0.0; LEAD / 2][..(LEAD / 2).min(p.size)])?;
            Some((p, Line::default()))
        }
        None => None,
    };
    let mut out = Out {
        shared,
        input: &setup.input.id,
        line: Line::default(),
        monitor,
        new: 0,
    };
    let mut cushion = Cushion::default();
    let mut piece = vec![0.0; (2 * size).min(wire.size).max(LEAD)];
    // SAFETY: the client is initialised.
    unsafe { capture.client.Start()? };
    if let Some((p, _)) = &out.monitor {
        p.start()?;
    }
    wire.start()?;
    let mut dry = 0;
    let mut gain = f32::from_bits(shared.gain.load(Relaxed));
    let mut before = Instant::now();
    let mut misses = Misses::new(before);
    let mut previous_shared_wake: Option<Instant> = None;
    while !shared.reopen.load(Relaxed) {
        // SAFETY: the event stays open for the session.
        if unsafe { WaitForSingleObject(event.0, 500) } != WAIT_OBJECT_0 {
            return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
        }
        let woke = Instant::now();
        if !wire.alone {
            health.shared_wake(&mut previous_shared_wake, woke, period);
        }
        if shared.fresh.load(Relaxed) {
            if let Ok(plan) = shared.plan.try_lock() {
                shared.fresh.store(false, Relaxed);
                if let Some(plan) = &*plan {
                    chain.set(plan);
                }
            }
        }
        out.new = 0;
        capture.cut_off = shared.recording.load(Relaxed).then_some(0);
        // The shared wire starts with one period. Its event may already be late:
        // waiting from the wake time can miss the next drain even when Line is full.
        // Drain all available input now and count this batch as just in time.
        capture.read(&mut chain, health, &mut out)?;
        if let Some(n) = capture.cut_off.filter(|n| *n > 0) {
            shared.cut_off.fetch_add(n, Relaxed);
        }
        let free = if wire.alone {
            size
        } else {
            let queued = wire.queued()?;
            health.shared_write(&mut cushion, Instant::now(), size, wire.size, queued, &out.line)
        };
        out.line.take(&mut piece[..free], out.new);
        if wire.alone {
            let to = f32::from_bits(shared.gain.load(Relaxed));
            wire_gain(&mut piece[..free], &mut gain, to);
        }
        wire.write(&piece[..free])?;
        // Two pieces are on the way at any time. So this one was too late when two have gone since the wake-up before.
        let late = wire.alone && std::mem::replace(&mut before, woke).elapsed() > period * 2;
        let missing = out.line.dry - dry;
        health.dry += u64::from(missing);
        health.missed += u64::from(late);
        dry = out.line.dry;
        shared.gaps.fetch_add(missing + u32::from(late), Relaxed);
        if wire.alone && (late || missing > 0) {
            if let Some(next) = misses.missed(woke, shared.pace.load(Relaxed)) {
                match PIECES.get(next) {
                    Some(piece) => log!("microphone: repeated gaps at {} ms, trying {} ms", period.as_millis(), piece.as_millis()),
                    None => log!("microphone: repeated gaps at {} ms, switching to the shared mixer", period.as_millis()),
                }
                shared.pace.store(next, Relaxed);
                shared.rewire.store(true, Relaxed);
            }
        }
        if shared.rewire.swap(false, Relaxed) {
            // It can only be there once.
            drop(wire);
            // SAFETY: the event is open. A signal left by the old stream would count as the first piece of the new one.
            unsafe { ResetEvent(event.0)? };
            Wire { player: wire, period, size } = Wire::open(shared, setup, &event)?;
            health.opened(wire.alone, size);
            wire.start()?;
            cushion = Cushion::default();
            piece.resize((2 * size).min(wire.size).max(LEAD), 0.0);
            // The shared mixer does not keep it up to date.
            gain = f32::from_bits(shared.gain.load(Relaxed));
            before = Instant::now();
            misses = Misses::new(before);
            previous_shared_wake = None;
            continue;
        }
        if woke.elapsed() + Duration::from_micros(300) > period {
            shared.late.fetch_add(1, Relaxed);
            health.late += 1;
        }
        if let Some((p, line)) = &mut out.monitor {
            let free = LEAD.min(p.size).saturating_sub(p.queued()?);
            line.take(&mut piece[..free], 0);
            p.write(&piece[..free])?;
        }
    }
    // SAFETY: stopping is allowed in any state.
    unsafe {
        let _ = capture.client.Stop();
    }
    Ok(())
}

/// Plays the test recording once.
fn play(shared: &Shared, token: usize, sound: &[f32]) -> Result<()> {
    let _com = Com::new()?;
    let all = device::list()?;
    let Some(d) = device::pick(&all, &lock(&shared.outputs)).map(|d| d.id.clone()) else {
        return Ok(());
    };
    let p = Player::new(&d, 0, true)?;
    let mut rest = sound;
    let mut started = false;
    while shared.play_token.load(Relaxed) == token && (!rest.is_empty() || p.queued()? > 0) {
        let (now, later) = rest.split_at(rest.len().min(p.size - p.queued()?));
        p.write(now)?;
        rest = later;
        if !started {
            p.start()?;
            started = true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuning_recording_rejects_a_second_physical_input_without_mixing_samples() {
        let mut tape = Tape {
            samples: Vec::with_capacity(8),
            one_input: true,
            ..Tape::default()
        };
        assert!(!tape.append("mic A", &[0.1, 0.2]));
        assert!(!tape.append("mic A", &[0.3]));
        assert!(tape.append("mic B", &[0.5, 0.6]));
        assert!(tape.changed);
        assert_eq!(tape.input.as_deref(), Some("mic A"));
        assert_eq!(tape.samples, vec![0.1, 0.2, 0.3]);
        let mut ordinary = Tape {
            samples: Vec::with_capacity(8),
            ..Tape::default()
        };
        assert!(!ordinary.append("mic A", &[0.1]));
        assert!(!ordinary.append("mic B", &[0.2]));
        assert!(!ordinary.changed);
        assert_eq!(ordinary.samples, vec![0.1, 0.2]);
    }

    #[test]
    fn old_preview_completion_cannot_clear_a_new_playback() {
        let current = AtomicUsize::new(0);
        let first = next_play_token(&current);
        current.fetch_and(!1, Relaxed);
        let second = next_play_token(&current);
        assert_ne!(first, second);
        assert!(current.compare_exchange(first, first & !1, Relaxed, Relaxed).is_err());
        assert_eq!(current.load(Relaxed), second);
        assert!(current.compare_exchange(second, second & !1, Relaxed, Relaxed).is_ok());
        assert_eq!(current.load(Relaxed) & 1, 0);
    }

    #[test]
    fn a_discontinuity_fades_without_delaying_or_changing_other_packets() {
        let mut s = Splice::default();
        let mut a = [[0.4]; 100];
        s.packet(&mut a, true, false);
        assert_eq!(a, [[0.4]; 100]); // startup flag is not a discontinuity
        let mut b = [[-0.4]; 48];
        s.packet(&mut b, true, false);
        assert_eq!(b[0], [0.4]);
        assert_eq!(s.left, 48);
        let mut c = [[-0.4]; 100];
        s.packet(&mut c, false, false);
        assert_eq!(c[0], [0.0]);
        assert_eq!(c[48..], [[-0.4]; 52]);
        assert_eq!(s.left, 0);
        let mut d = [[0.3]; 100];
        s.packet(&mut d, false, false);
        assert_eq!(d, [[0.3]; 100]);
    }

    #[test]
    fn unavailable_echo_reference_is_nonfatal_and_clears_on_success() {
        let mic = Mic {
            shared: Arc::default(),
            supervisor: None,
        };
        assert!(!mic.stats().echo_reference_failed);
        echo_reference(&mic.shared, Err(windows::Win32::Foundation::E_NOINTERFACE.into()));
        assert!(mic.stats().echo_reference_failed);
        assert!(mic.stats().problem.is_none());
        echo_reference(&mic.shared, Ok(()));
        assert!(!mic.stats().echo_reference_failed);
    }

    #[test]
    fn learned_pace_is_reset_only_for_a_changed_route() {
        let mut route = PaceRoute::default();
        let pace = AtomicUsize::new(0);
        route.select("input-a", "wire-a", &pace);
        pace.store(PIECES.len(), Relaxed);
        route.select("input-a", "wire-a", &pace);
        assert_eq!(pace.load(Relaxed), PIECES.len());
        route.select("input-b", "wire-a", &pace);
        assert_eq!(pace.load(Relaxed), 0);
        pace.store(2, Relaxed);
        route.select("input-b", "wire-a", &pace);
        assert_eq!(pace.load(Relaxed), 2);
        route.select("input-b", "wire-b", &pace);
        assert_eq!(pace.load(Relaxed), 0);
    }

    #[test]
    fn truncated_packet_marks_the_next_nonempty_packet_not_the_current_one() {
        let mut s = Splice::default();
        let mut a = [[0.4]; 100];
        s.packet(&mut a, false, true);
        assert_eq!(a, [[0.4]; 100]);
        s.packet(&mut [], false, false);
        let mut b = [[-0.4]; 100];
        s.packet(&mut b, false, false);
        assert_eq!(b[0], [0.4]);
        assert_eq!(b[96..], [[-0.4]; 4]);
        let mut c = [[0.3]; 100];
        s.packet(&mut c, false, false);
        assert_eq!(c, [[0.3]; 100]);

        // A Windows discontinuity flag must not consume or suppress a new truncation.
        s.packet(&mut a, true, true);
        s.packet(&mut b, false, false);
        assert_eq!(b[0], a[99]);
    }
    #[test]
    fn input_discontinuities_are_distinct_from_startup_and_output_gaps() {
        use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY;
        let flag = AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32;
        let mut h = Health::default();
        h.opened(true, 144);
        h.packet(flag, &[[0.0]], 0);
        assert!(h.first_discontinuity);
        assert_eq!(h.discontinuities, 0);
        h.packet(0, &[[1.0], [-1.0], [0.98]], 0);
        h.packet(flag | AUDCLNT_BUFFERFLAGS_SILENT.0 as u32, &[[0.0]], 4);
        h.opened(false, 480);
        assert_eq!((h.packets, h.discontinuities, h.near_full_scale, h.truncated_frames), (3, 1, 2, 4));
        assert_eq!((h.dry, h.missed, h.late), (0, 0, 0));
        assert_eq!((h.opens, h.last_exclusive, h.last_frames), (2, false, 480));
    }

    // Return missing frames at the mixer and the largest queue after a write.
    fn mixer(pattern: &[usize], packet: usize, ppm: usize, capacity: usize, adaptive: bool) -> (usize, usize) {
        let start = Instant::now();
        let mut cushion = Cushion::default();
        let mut line = Line::default();
        let (mut time, mut captured, mut holes, mut peak) = (0, 0, 0, 0);
        let mut queued = 480usize;
        let mut piece = [0.0; 960];
        for step in 0..184 {
            let previous = time;
            time += if step < 64 { 10_000 } else { pattern[(step - 64) % pattern.len()] };
            for _ in previous / 10_000..time / 10_000 {
                holes += 480usize.saturating_sub(queued);
                queued = queued.saturating_sub(480);
            }
            let available = (time as u64 * 48 * (1_000_000 + ppm as u64) / 1_000_000_000) as usize;
            let before = captured;
            while captured + packet <= available {
                line.put(&[0.5; 480][..packet]);
                captured += packet;
            }
            let n = if adaptive {
                cushion.write(start + Duration::from_micros(time as u64), 480, capacity, queued, &line)
            } else {
                480 - queued
            };
            line.take(&mut piece[..n], captured - before);
            if step >= 64 {
                assert!(piece[..n].iter().all(|x| (*x - 0.5).abs() < 0.001), "step {step}");
            }
            assert_eq!(line.dry, 0);
            queued += n;
            assert!(queued <= capacity);
            peak = peak.max(queued);
        }
        (holes, peak)
    }

    #[test]
    fn shared_cushion_covers_repeated_mixer_gaps() {
        for pattern in [&[12_000][..], &[15_000], &[20_000], &[10_000, 20_000, 20_000, 11_000, 9_000, 10_000]] {
            for (packet, ppm) in [(480, 0), (144, 0), (144, 200)] {
                let old = mixer(pattern, packet, ppm, 960, false);
                let new = mixer(pattern, packet, ppm, 960, true);
                assert_eq!(new, (3 * 480, 960));
                assert!(new.0 < old.0);
            }
        }
    }

    #[test]
    fn shared_cushion_waits_for_surplus_input() {
        let mut line = Line::default();
        let mut piece = [0.0; 960];
        let mut cushion = Cushion::default();
        let start = Instant::now();
        for i in 0..5 {
            // At the third gap even a full extra period would run Line dry.
            let packets = [5, 3, 4, 3, 8][i];
            for _ in 0..packets {
                line.put(&[0.5; 144]);
            }
            let n = cushion.write(start + Duration::from_millis(20 * i as u64), 480, 960, 0, &line);
            assert_eq!(n, if i == 4 { 960 } else { 480 });
            line.take(&mut piece[..n], packets * 144);
            assert_eq!(line.dry, 0);
            if i > 0 {
                assert!(piece[..n].iter().all(|x| (*x - 0.5).abs() < 0.001));
            }
        }
    }

    #[test]
    fn shared_cushion_respects_capacity() {
        assert_eq!(mixer(&[20_000], 480, 0, 480, true), (120 * 480, 480));
        assert_eq!(mixer(&[20_000], 480, 0, 720, true), (3 * 480 + 117 * 240, 720));
    }

    #[test]
    fn shared_cushion_ignores_jitter_and_one_stall() {
        let mut isolated = [10_000; 120];
        isolated[20] = 50_000;
        for pattern in [&[10_000][..], &[10_002], &[15_000, 5_000], &isolated] {
            let old = mixer(pattern, 144, 200, 960, false);
            assert_eq!(mixer(pattern, 144, 200, 960, true), old);
        }
    }

    #[test]
    fn shared_cushion_counts_one_raise_per_open() {
        let mut health = Health::default();
        let line = Line::default();
        let mut now = Instant::now();
        for previous in 0..2 {
            let mut cushion = Cushion::default();
            for wake in 0..6 {
                health.shared_write(&mut cushion, now, 480, 960, 0, &line);
                assert_eq!(health.shared_raised, previous + u32::from(wake >= 3));
                now += Duration::from_millis(20);
            }
        }
    }

    #[test]
    fn shared_wake_observations_ignore_first_wake_and_rewire() {
        let mut h = Health::default();
        let mut previous = None;
        let mut now = Instant::now();
        let nominal = Duration::from_millis(10);
        h.shared_wake(&mut previous, now, nominal);
        assert_eq!(h.shared_wake_intervals, 0);
        for gap in [10_000, 14_999, 15_000, 19_980] {
            now += Duration::from_micros(gap);
            h.shared_wake(&mut previous, now, nominal);
        }
        assert_eq!(h.shared_wake_intervals, 4);
        assert_eq!(h.shared_wake_ge_1_5_nominal_periods, 2);
        assert_eq!(h.shared_max_wake_us, 19_980);
        // A rewire starts measuring from a new first wake, not the old session.
        previous = None;
        now += Duration::from_secs(3);
        h.shared_wake(&mut previous, now, nominal);
        assert_eq!(h.shared_wake_intervals, 4);
        h.shared_wake(&mut previous, now + nominal, nominal);
        assert_eq!(h.shared_wake_intervals, 5);
        assert_eq!(h.shared_wake_ge_1_5_nominal_periods, 2);
        assert_eq!(h.shared_max_wake_us, 19_980);
        assert_eq!((h.dry, h.missed, h.late), (0, 0, 0));
    }

    #[test]
    fn shared_render_wake_gap_can_hide_from_old_health_counters() {
        // Model a device that drains the one-period shared wire every 10 ms.
        // Capture keeps delivering complete packets; one render wake is lost.
        // The device plays silence before the next wake, but the software Line
        // has enough sound when we finally service it. No endpoint is opened.
        let mut h = Health::default();
        let mut line = Line::default();
        let period = Duration::from_millis(10);
        let mut queued = 480usize;
        let mut device_missing = 0;
        let mut last = 0;
        let mut previous = None;
        let start = Instant::now();
        h.opened(false, 480);
        for r in 1..=200 {
            device_missing += 480 - queued;
            queued = 0;
            if r == 100 {
                continue;
            }
            let wake = start + period * r;
            h.shared_wake(&mut previous, wake, period);
            for _ in last..r {
                h.packet(0, &[[0.2]; 480], 0);
                line.put(&[0.2; 480]);
                line.note_arrival(480);
            }
            let mut piece = [0.0; 480];
            let old_dry = line.dry;
            line.take(&mut piece, 480 * (r - last) as usize);
            h.dry += u64::from(line.dry - old_dry);
            // No exclusive wake loss inference; elapsed in the thread after
            // this wake is only 100 us, so `late` also stays zero as in run_session.
            queued = piece.len();
            last = r;
        }
        assert_eq!(device_missing, 480);
        assert_eq!((h.dry, h.missed, h.late, h.discontinuities), (0, 0, 0, 0));
        assert_eq!(h.packets, 200);
        assert_eq!(h.shared_max_wake_us, 20_000);
        assert_eq!(h.shared_wake_intervals, 198);
        assert_eq!(h.shared_wake_ge_1_5_nominal_periods, 1);
    }

    #[test]
    fn steam_microphone_stays_shared_at_every_pace() {
        let wire = |name: &str, adapter: &str| Device {
            id: String::new(),
            name: name.into(),
            adapter: adapter.into(),
        };
        let steam = wire("RustySteel - Microphone", "2- Steam Streaming Microphone");
        let sonar = wire("SteelSeries Sonar - Microphone", "SteelSeries Sonar Virtual Audio Device");
        for (pace, piece) in PIECES.into_iter().enumerate() {
            assert_eq!(Wire::exclusive(&steam, pace, false), None);
            assert_eq!(Wire::exclusive(&sonar, pace, true), None);
            assert_eq!(Wire::exclusive(&sonar, pace, false), Some(piece));
        }
        assert_eq!(Wire::exclusive(&sonar, PIECES.len(), false), None);
    }

    #[test]
    fn repeated_losses_reach_shared_mode_but_isolated_losses_do_not() {
        let start = Instant::now();
        let later = start + CALM + Duration::from_millis(1);
        for pace in 0..=PIECES.len() {
            let mut misses = Misses::new(start);
            for _ in 1..TOO_LATE {
                assert_eq!(misses.missed(start, pace), None);
            }
            for _ in 1..TOO_LATE {
                assert_eq!(misses.missed(later, pace), None);
            }
            assert_eq!(misses.missed(later, pace), (pace < PIECES.len()).then_some(pace + 1));
        }
    }

    fn voice_plan(steady: f32) -> Plan {
        use rustysteel_dsp::{
            eq::{Band, Kind, SECTIONS},
            polish,
            voice::Settings,
        };
        Plan {
            settings: Settings { steady, ..Settings::OFF },
            bands: [Band {
                enabled: false,
                q: 1.0,
                frequency: 1000.0,
                gain: 0.0,
                kind: Kind::Peak,
            }; SECTIONS],
            gain: 1.0,
            echo: false,
            changer: None,
            polish: polish::Settings::OFF,
            studio: None,
        }
    }

    /// Packets of 480 frames through the steady noise reduction, which hands them on in pieces of 128, to an end that takes
    /// 144. Returns how often it ran dry, and the frame at which sound was first heard. Without `whole` the queue only
    /// gets to know the pieces.
    fn reduced_voice(whole: bool) -> (u32, usize) {
        let mut chain = Chain::new(&voice_plan(0.5));
        let shared = Shared::default();
        let mut out = Out {
            shared: &shared,
            input: "",
            line: Line::default(),
            monitor: None,
            new: 0,
        };
        let mut piece = [0.0f32; 144];
        let mut made = 0usize;
        let mut first = None;
        for round in 1..=RATE as usize * 10 / piece.len() {
            let now = round * piece.len();
            out.new = 0;
            while made + 480 <= now {
                let mono: [[f32; 1]; 480] = std::array::from_fn(|i| [((made + i) as f32 * 0.13).sin() * 0.3]);
                if whole {
                    out.packet(&mut chain, &mono);
                } else {
                    chain.process(&mono, |x| out.put(x.as_flattened()));
                }
                made += mono.len();
            }
            out.line.take(&mut piece, out.new);
            if first.is_none() {
                first = piece.iter().position(|x| x.abs() > 1e-3).map(|at| now + at);
            }
        }
        (out.line.dry, first.expect("no sound came out"))
    }

    #[test]
    fn effects_that_work_in_blocks_do_not_make_the_queue_run_dry() {
        let (old_dry, old_first) = reduced_voice(false);
        let (dry, first) = reduced_voice(true);
        println!("pieces: dry={old_dry} first={old_first}, whole packets: dry={dry} first={first}");
        assert!(old_dry > 0, "the pieces alone no longer show the problem");
        assert_eq!(dry, 0);
        // It waits for the second packet, three pieces later, and not longer.
        assert_eq!(first - old_first, 3 * 144);
    }

    #[test]
    fn unprocessed_physical_packet_is_bit_identical() {
        let shared = Shared::default();
        let make_out = || Out {
            shared: &shared,
            input: "",
            line: Line::default(),
            monitor: None,
            new: 0,
        };
        let (mut before, mut after) = (make_out(), make_out());
        let (mut a, mut b) = (Chain::new(&voice_plan(0.0)), Chain::new(&voice_plan(0.0)));
        let (mut x, mut y) = ([0.0f32; 144], [0.0f32; 144]);
        let mut made = 0usize;
        for round in 1..=1000 {
            before.new = 0;
            after.new = 0;
            while made + 480 <= round * x.len() {
                let mono: [[f32; 1]; 480] = std::array::from_fn(|i| [((made + i) as f32 * 0.13).sin() * 0.3]);
                a.process(&mono, |v| before.put(v.as_flattened()));
                after.packet(&mut b, &mono);
                made += mono.len();
            }
            before.line.take(&mut x, before.new);
            after.line.take(&mut y, after.new);
            assert_eq!(x.map(f32::to_bits), y.map(f32::to_bits));
        }
        assert_eq!(before.line.dry, after.line.dry);
    }

    #[test]
    fn unknown_volume_is_immediately_silent_and_recovers_from_zero() {
        let mut gain = 1.0;
        let mut piece = [1.0; 4];
        wire_gain(&mut piece, &mut gain, f32::NAN);
        assert_eq!((piece, gain), ([0.0; 4], 0.0));
        piece = [1.0; 4];
        wire_gain(&mut piece, &mut gain, 0.001);
        assert_eq!(piece, [0.00025, 0.0005, 0.00075, 0.001]);
        piece = [1.0; 4];
        wire_gain(&mut piece, &mut gain, 0.001);
        assert_eq!(piece, [0.001; 4]);
        gain = f32::NAN; // a rewire before metadata becomes available
        piece = [1.0; 4];
        wire_gain(&mut piece, &mut gain, 0.0);
        assert_eq!((piece, gain), ([0.0; 4], 0.0));
    }

    #[test]
    fn a_muted_microphone_is_silent() {
        let mut piece = [1.0; 4];
        fade(&mut piece, 1.0, 0.0);
        assert_eq!(piece, [0.75, 0.5, 0.25, 0.0]);
        piece = [1.0; 4];
        fade(&mut piece, 0.0, 0.0);
        assert_eq!(piece, [0.0; 4]);
        piece = [1.0; 4];
        fade(&mut piece, 0.5, 0.5);
        assert_eq!(piece, [0.5; 4]);
    }

    #[test]
    fn stays_open_for_an_app_that_starts_again_at_once() {
        let (mut l, start) = (Linger::default(), Instant::now());
        let mut on = |needed, ms| l.on(needed, start + Duration::from_millis(ms));
        assert_eq!(on(true, 0), Some(STEADY));
        assert_eq!(on(true, 5000), Some(STEADY));
        assert_eq!(on(false, 5900), Some(STEADY));
        assert_eq!(on(false, 6500), Some(Duration::from_millis(400)));
        assert_eq!(on(true, 6800), Some(STEADY));
        assert!(on(false, 7000).is_some() && on(false, 7999).is_some());
        assert!(on(false, 8000).is_none() && on(false, 9000).is_none());
    }
}
