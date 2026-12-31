//! Per-stage pipeline recording.
//!
//! While recording is armed, every real phone-mic stream gets a session
//! directory under the configured root. The audio path copies each hop into
//! fixed-capacity SPSC rings (raw in, after every chain node in actual chain
//! order, final out); a writer thread opens float WAV files and writes the
//! manifest. The hot path never allocates or blocks: a full ring drops the hop
//! and counts it, and disk failures only mark the recording incomplete.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::stage::StageKind;

/// One WAV per tap point: raw in + one per chain node + final out.
pub const MAX_TAPS: usize = StageKind::COUNT + 2;

/// Hops buffered per tap (10 ms each): 5 s of slack for a slow disk before
/// hops start dropping. Recording never makes the audio path wait.
const RECORD_RING_CAPACITY: usize = 500;

/// Update WAV headers every this many hops (1 s at 10 ms per hop), so an
/// interrupted file still has a valid length up to the last checkpoint.
const CHECKPOINT_HOPS: u64 = 100;

/// Snapshot of one chain node used by the recorder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeView {
    pub enabled: bool,
    pub bypassed: bool,
    pub latency_samples: u64,
}

impl NodeView {
    pub fn active(self) -> bool {
        self.enabled && !self.bypassed
    }
}

/// Read-only recording state for the desktop UI.
#[derive(Clone, Debug, Default)]
pub struct RecordingStatus {
    pub armed: bool,
    pub active: bool,
    pub dropped_hops: u64,
    pub bytes_written: u64,
    pub started_unix_ms: u64,
    pub session_dir: Option<PathBuf>,
    pub root_dir: Option<PathBuf>,
}

struct Shared {
    active: AtomicBool,
    dropped: AtomicU64,
    bytes_written: AtomicU64,
    started_unix_ms: AtomicU64,
    session_dir: Mutex<Option<PathBuf>>,
    root: Mutex<Option<PathBuf>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
            bytes_written: AtomicU64::new(0),
            started_unix_ms: AtomicU64::new(0),
            session_dir: Mutex::new(None),
            root: Mutex::new(None),
        }
    }

    fn snapshot(&self) -> RecordingStatus {
        RecordingStatus {
            armed: false,
            active: self.active.load(Ordering::Acquire),
            dropped_hops: self.dropped.load(Ordering::Relaxed),
            bytes_written: self.bytes_written.load(Ordering::Relaxed),
            started_unix_ms: self.started_unix_ms.load(Ordering::Acquire),
            session_dir: self.session_dir.lock().ok().and_then(|p| p.clone()),
            root_dir: self.root.lock().ok().and_then(|p| p.clone()),
        }
    }
}

#[derive(Clone, Copy)]
struct RecordedHop {
    generation: u64,
    samples: [f32; HOP_SAMPLES],
}

struct HopProducer {
    producer: Producer<RecordedHop>,
}

struct HopConsumer {
    consumer: Consumer<RecordedHop>,
}

impl HopProducer {
    fn push(&mut self, generation: u64, hop: &[f32; HOP_SAMPLES], dropped: &AtomicU64) {
        if self
            .producer
            .push(RecordedHop {
                generation,
                samples: *hop,
            })
            .is_err()
        {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    StreamEnded,
    Replaced,
    Disabled,
    Paused,
    Reset,
    ChainChanged,
    Shutdown,
    WriteError,
}

impl StopReason {
    fn as_str(self) -> &'static str {
        match self {
            StopReason::StreamEnded => "stream_ended",
            StopReason::Replaced => "replaced",
            StopReason::Disabled => "disabled",
            StopReason::Paused => "paused",
            StopReason::Reset => "reset",
            StopReason::ChainChanged => "chain_changed",
            StopReason::Shutdown => "shutdown",
            StopReason::WriteError => "write_error",
        }
    }
}

enum Command {
    Close(CloseCommand),
    Start(StartCommand),
    Stop(StopCommand),
    State(StateCommand),
    Shutdown,
}

struct CloseCommand {
    session_id: u64,
    reason: StopReason,
}

struct StartCommand {
    generation: u64,
    session_id: u64,
    new_session: bool,
    segment_index: u32,
    stream_epoch: u64,
    started_unix_ms: u64,
    taps: Vec<TapSpec>,
    chain: Vec<NodeMeta>,
}

struct StopCommand {
    generation: u64,
    reason: StopReason,
}

struct StateCommand {
    generation: u64,
    segment_index: u32,
    sample: u64,
    nodes: Vec<NodeMeta>,
}

#[derive(Clone, Serialize)]
struct TapSpec {
    file: String,
    role: &'static str,
    stage: Option<StageKind>,
    enabled: Option<bool>,
    bypassed: Option<bool>,
    latency_samples: u64,
    chain_index: Option<usize>,
}

#[derive(Clone, Serialize)]
struct NodeMeta {
    stage: StageKind,
    enabled: bool,
    bypassed: bool,
    active: bool,
    latency_samples: u64,
}

fn node_metas(layout: &[StageKind], nodes: &[NodeView]) -> Vec<NodeMeta> {
    layout
        .iter()
        .zip(nodes)
        .map(|(&stage, node)| NodeMeta {
            stage,
            enabled: node.enabled,
            bypassed: node.bypassed,
            active: node.active(),
            latency_samples: node.latency_samples,
        })
        .collect()
}

struct TapLayout {
    taps: Vec<TapSpec>,
    chain: Vec<NodeMeta>,
    active_layout: Vec<StageKind>,
    active_latencies: Vec<u64>,
    position_taps: Vec<usize>,
    output_tap: usize,
}

/// Build the per-segment recording layout. Only nodes that will actually
/// process audio get a WAV: raw, effective nodes in chain order, and output.
/// The full configured chain is still recorded as metadata for comparison.
fn build_tap_layout(layout: &[StageKind], nodes: &[NodeView]) -> TapLayout {
    let mut taps = Vec::with_capacity(layout.len() + 2);
    taps.push(TapSpec {
        file: "000-raw.wav".to_owned(),
        role: "raw",
        stage: None,
        enabled: None,
        bypassed: None,
        latency_samples: 0,
        chain_index: None,
    });
    let mut active_layout = Vec::new();
    let mut active_latencies = Vec::new();
    let mut position_taps = vec![0usize; layout.len()];
    let mut cumulative_latency = 0u64;
    for (position, (&stage, node)) in layout.iter().zip(nodes).enumerate() {
        if !node.active() {
            continue;
        }
        active_layout.push(stage);
        active_latencies.push(node.latency_samples);
        let tap_index = active_layout.len();
        position_taps[position] = tap_index;
        cumulative_latency = cumulative_latency.saturating_add(node.latency_samples);
        taps.push(TapSpec {
            file: format!("{:03}-{}.wav", tap_index, stage.as_str()),
            role: "node",
            stage: Some(stage),
            enabled: Some(node.enabled),
            bypassed: Some(node.bypassed),
            latency_samples: cumulative_latency,
            chain_index: Some(position),
        });
    }
    let output_tap = active_layout.len() + 1;
    taps.push(TapSpec {
        file: format!("{:03}-output.wav", output_tap),
        role: "output",
        stage: None,
        enabled: None,
        bypassed: None,
        latency_samples: cumulative_latency,
        chain_index: None,
    });
    TapLayout {
        taps,
        chain: node_metas(layout, nodes),
        active_layout,
        active_latencies,
        position_taps,
        output_tap,
    }
}

fn active_layout_matches(
    layout: &[StageKind],
    nodes: &[NodeView],
    expected: &[StageKind],
    expected_latencies: &[u64],
) -> bool {
    let mut active = 0usize;
    for (&kind, node) in layout.iter().zip(nodes) {
        if !node.active() {
            continue;
        }
        if expected.get(active) != Some(&kind)
            || expected_latencies.get(active) != Some(&node.latency_samples)
        {
            return false;
        }
        active += 1;
    }
    active == expected.len()
}

struct StreamSession {
    session_id: u64,
    stream_epoch: u64,
    next_segment_index: u32,
}

struct ActiveCapture {
    generation: u64,
    stream_epoch: u64,
    segment_index: u32,
    layout: Vec<StageKind>,
    active_layout: Vec<StageKind>,
    active_latencies: Vec<u64>,
    position_taps: Vec<usize>,
    output_tap: usize,
    last_nodes: Vec<NodeView>,
    sequence: u64,
}

/// Audio-side half: copies hops into per-tap rings and emits lifecycle
/// commands. Dropped into the chain under the DSP lock.
pub struct RecordTaps {
    producers: Vec<HopProducer>,
    sender: Option<SyncSender<Command>>,
    armed: bool,
    active: Option<ActiveCapture>,
    next_session_id: u64,
    next_generation: u64,
    stream_session: Option<StreamSession>,
    retired_epoch: Option<u64>,
    shared: Arc<Shared>,
}

impl RecordTaps {
    pub fn set_armed(&mut self, armed: bool) {
        if armed {
            self.armed = true;
            return;
        }
        if !self.armed {
            return;
        }
        self.armed = false;
        if self.active.is_some() {
            // Keep the stream session open: re-arming during the same phone
            // mic stream continues in the same directory with a new segment.
            self.stop_active(StopReason::Paused);
        }
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }

    /// Close the active segment when master audio processing is turned off.
    /// Keeps the stream session open so re-enabling within the same mic stream
    /// appends a new segment in the same directory.
    pub fn stop_for_disabled(&mut self) {
        if self.active.is_some() {
            self.stop_active(StopReason::Disabled);
        }
    }

    /// Called once per hop before processing. Starts a session directory per
    /// mic stream, and a fresh segment within it when the switch, active node
    /// set, or chain order changes.
    pub fn begin_hop(&mut self, epoch: u64, layout: &[StageKind], nodes: &[NodeView]) -> bool {
        if !self.armed || self.sender.is_none() {
            return false;
        }
        if let Some(active) = &self.active {
            let active_epoch = active.stream_epoch;
            if epoch < active_epoch {
                return false;
            }
            if active_epoch == epoch
                && active.layout.as_slice() == layout
                && active_layout_matches(
                    layout,
                    nodes,
                    &active.active_layout,
                    &active.active_latencies,
                )
            {
                return true;
            }
            if active_epoch == epoch {
                self.stop_active(StopReason::ChainChanged);
                return self.start_for_stream(epoch, layout, nodes, false);
            }
            self.stop_active(StopReason::Replaced);
            self.close_stream_session(active_epoch, StopReason::Replaced);
            return self.start_for_stream(epoch, layout, nodes, true);
        }
        if self.retired_epoch.is_some_and(|retired| epoch <= retired) {
            return false;
        }
        if let Some(session) = &self.stream_session {
            if session.stream_epoch == epoch {
                return self.start_for_stream(epoch, layout, nodes, false);
            }
            let previous = session.stream_epoch;
            self.close_stream_session(previous, StopReason::Replaced);
        }
        self.start_for_stream(epoch, layout, nodes, true)
    }

    /// Push one hop after tap `index` (0 = raw, 1..=active nodes, last = output).
    pub fn push(&mut self, index: usize, hop: &[f32; HOP_SAMPLES]) {
        let Some(active) = &self.active else {
            return;
        };
        let generation = active.generation;
        if let Some(producer) = self.producers.get_mut(index) {
            producer.push(generation, hop, &self.shared.dropped);
        }
    }

    /// Push the result after configured chain position `position`, only when
    /// that node was active for this segment. Disabled/bypassed nodes have no
    /// tap and are skipped here.
    pub fn push_node(&mut self, position: usize, hop: &[f32; HOP_SAMPLES]) {
        let Some(active) = &self.active else {
            return;
        };
        let Some(&tap_index) = active.position_taps.get(position) else {
            return;
        };
        if tap_index == 0 {
            return;
        }
        let generation = active.generation;
        if let Some(producer) = self.producers.get_mut(tap_index) {
            producer.push(generation, hop, &self.shared.dropped);
        }
    }

    pub fn push_output(&mut self, hop: &[f32; HOP_SAMPLES]) {
        let Some(active) = &self.active else {
            return;
        };
        let generation = active.generation;
        if let Some(producer) = self.producers.get_mut(active.output_tap) {
            producer.push(generation, hop, &self.shared.dropped);
        }
    }

    /// Called after processing a hop; records node state changes at the
    /// boundary following this hop.
    pub fn finish_hop(&mut self, nodes: &[NodeView]) {
        let event = {
            let Some(active) = self.active.as_mut() else {
                return;
            };
            active.sequence = active.sequence.saturating_add(1);
            if active.last_nodes.as_slice() == nodes {
                return;
            }
            active.last_nodes.clear();
            active.last_nodes.extend_from_slice(nodes);
            StateCommand {
                generation: active.generation,
                segment_index: active.segment_index,
                sample: active.sequence.saturating_mul(HOP_SAMPLES as u64),
                nodes: node_metas(&active.layout, nodes),
            }
        };
        self.send(Command::State(event));
    }

    /// End the stream session belonging to `epoch`; late epochs and unknown
    /// ids are ignored, so a released lease can never close the next stream.
    pub fn end_stream(&mut self, epoch: u64, reason: StopReason) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.stream_epoch == epoch)
        {
            self.retired_epoch = Some(epoch);
            self.stop_active(reason);
        }
        if self
            .stream_session
            .as_ref()
            .is_some_and(|session| session.stream_epoch == epoch)
        {
            self.retired_epoch = Some(epoch);
            self.close_stream_session(epoch, reason);
        }
    }

    pub fn end_all(&mut self, reason: StopReason) {
        if let Some(active) = self.active.as_ref() {
            let epoch = active.stream_epoch;
            self.retired_epoch = Some(epoch);
            self.stop_active(reason);
            self.close_stream_session(epoch, reason);
        } else if let Some(session) = self.stream_session.as_ref() {
            let epoch = session.stream_epoch;
            self.retired_epoch = Some(epoch);
            self.close_stream_session(epoch, reason);
        }
    }

    fn close_stream_session(&mut self, epoch: u64, reason: StopReason) {
        let matches = self
            .stream_session
            .as_ref()
            .is_some_and(|session| session.stream_epoch == epoch);
        if !matches {
            return;
        }
        if let Some(session) = self.stream_session.take() {
            self.send(Command::Close(CloseCommand {
                session_id: session.session_id,
                reason,
            }));
        }
    }

    fn start_for_stream(
        &mut self,
        epoch: u64,
        layout: &[StageKind],
        nodes: &[NodeView],
        new_session: bool,
    ) -> bool {
        let (session_id, segment_index) = if new_session {
            let session_id = self.next_session_id;
            self.next_session_id = self.next_session_id.saturating_add(1);
            self.stream_session = Some(StreamSession {
                session_id,
                stream_epoch: epoch,
                next_segment_index: 2,
            });
            self.shared
                .started_unix_ms
                .store(unix_ms(), Ordering::Release);
            (session_id, 1)
        } else {
            let Some(session) = self.stream_session.as_mut() else {
                return false;
            };
            if session.stream_epoch != epoch {
                return false;
            }
            let segment_index = session.next_segment_index;
            session.next_segment_index = session.next_segment_index.saturating_add(1);
            (session.session_id, segment_index)
        };
        self.start_segment(session_id, segment_index, new_session, epoch, layout, nodes);
        true
    }

    fn start_segment(
        &mut self,
        session_id: u64,
        segment_index: u32,
        new_session: bool,
        epoch: u64,
        layout: &[StageKind],
        nodes: &[NodeView],
    ) {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        let tap_layout = build_tap_layout(layout, nodes);
        self.retired_epoch = None;
        self.active = Some(ActiveCapture {
            generation,
            stream_epoch: epoch,
            segment_index,
            layout: layout.to_vec(),
            active_layout: tap_layout.active_layout,
            active_latencies: tap_layout.active_latencies,
            position_taps: tap_layout.position_taps,
            output_tap: tap_layout.output_tap,
            last_nodes: nodes.to_vec(),
            sequence: 0,
        });
        self.shared.active.store(true, Ordering::Release);
        self.send(Command::Start(StartCommand {
            generation,
            session_id,
            new_session,
            segment_index,
            stream_epoch: epoch,
            started_unix_ms: unix_ms(),
            taps: tap_layout.taps,
            chain: tap_layout.chain,
        }));
    }

    fn stop_active(&mut self, reason: StopReason) {
        let Some(active) = self.active.take() else {
            return;
        };
        self.shared.active.store(false, Ordering::Release);
        self.send(Command::Stop(StopCommand {
            generation: active.generation,
            reason,
        }));
    }

    fn send(&mut self, command: Command) {
        if let Some(sender) = &self.sender {
            match sender.try_send(command) {
                Ok(()) | Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => self.sender = None,
            }
        }
    }
}

/// Controller-side handle: owns the writer thread and exposes status.
pub struct RecorderHandle {
    sender: Option<SyncSender<Command>>,
    thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl RecorderHandle {
    pub fn status(&self) -> RecordingStatus {
        self.shared.snapshot()
    }

    pub fn shutdown(mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Command::Shutdown);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for RecorderHandle {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Command::Shutdown);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Create the tap rings and spawn the recorder writer thread.
pub fn recorder_pair(dir: PathBuf) -> (RecordTaps, RecorderHandle) {
    let _ = fs::create_dir_all(&dir);
    let mut producers = Vec::with_capacity(MAX_TAPS);
    let mut consumers = Vec::with_capacity(MAX_TAPS);
    for _ in 0..MAX_TAPS {
        let (producer, consumer) = RingBuffer::<RecordedHop>::new(RECORD_RING_CAPACITY);
        producers.push(HopProducer { producer });
        consumers.push(HopConsumer { consumer });
    }
    let shared = Arc::new(Shared::new());
    if let Ok(mut root) = shared.root.lock() {
        *root = Some(dir.clone());
    }
    let (tx, rx) = mpsc::sync_channel::<Command>(256);
    let thread_shared = Arc::clone(&shared);
    let thread = std::thread::Builder::new()
        .name("palmpad-recorder".into())
        .spawn(move || run_recorder(dir, consumers, rx, thread_shared))
        .ok();
    (
        RecordTaps {
            producers,
            sender: Some(tx.clone()),
            armed: false,
            active: None,
            next_session_id: 1,
            next_generation: 1,
            stream_session: None,
            retired_epoch: None,
            shared: Arc::clone(&shared),
        },
        RecorderHandle {
            sender: Some(tx),
            thread,
            shared,
        },
    )
}

#[derive(Clone, Serialize)]
struct EventLine {
    segment: u32,
    sample: u64,
    nodes: Vec<NodeMeta>,
}

struct SegmentManifest {
    index: u32,
    dir: String,
    started_utc: String,
    completed_utc: Option<String>,
    status: &'static str,
    reason: Option<&'static str>,
    stream_epoch: u64,
    dropped_hops: u64,
    taps: Vec<TapManifest>,
    chain: Vec<NodeMeta>,
}

#[derive(Clone, Serialize)]
struct TapManifest {
    file: String,
    role: &'static str,
    stage: Option<StageKind>,
    enabled: Option<bool>,
    bypassed: Option<bool>,
    latency_samples: u64,
    chain_index: Option<usize>,
    frames: u64,
}

impl From<&TapSpec> for TapManifest {
    fn from(spec: &TapSpec) -> Self {
        Self {
            file: spec.file.clone(),
            role: spec.role,
            stage: spec.stage,
            enabled: spec.enabled,
            bypassed: spec.bypassed,
            latency_samples: spec.latency_samples,
            chain_index: spec.chain_index,
            frames: 0,
        }
    }
}

struct Manifest {
    schema: u32,
    session_id: u64,
    created_utc: String,
    completed_utc: Option<String>,
    status: &'static str,
    reason: Option<&'static str>,
    sample_rate: u32,
    channels: u8,
    sample_format: &'static str,
    segments: Vec<SegmentManifest>,
}

impl Serialize for Manifest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = serializer.serialize_struct("Manifest", 10)?;
        out.serialize_field("schema", &self.schema)?;
        out.serialize_field("session_id", &self.session_id)?;
        out.serialize_field("created_utc", &self.created_utc)?;
        out.serialize_field("completed_utc", &self.completed_utc)?;
        out.serialize_field("status", &self.status)?;
        out.serialize_field("reason", &self.reason)?;
        out.serialize_field("sample_rate", &self.sample_rate)?;
        out.serialize_field("channels", &self.channels)?;
        out.serialize_field("sample_format", &self.sample_format)?;
        out.serialize_field("segments", &self.segments)?;
        out.end()
    }
}

impl Serialize for SegmentManifest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut out = serializer.serialize_struct("SegmentManifest", 10)?;
        out.serialize_field("index", &self.index)?;
        out.serialize_field("dir", &self.dir)?;
        out.serialize_field("started_utc", &self.started_utc)?;
        out.serialize_field("completed_utc", &self.completed_utc)?;
        out.serialize_field("status", &self.status)?;
        out.serialize_field("reason", &self.reason)?;
        out.serialize_field("stream_epoch", &self.stream_epoch)?;
        out.serialize_field("dropped_hops", &self.dropped_hops)?;
        out.serialize_field("taps", &self.taps)?;
        out.serialize_field("chain", &self.chain)?;
        out.end()
    }
}

struct SessionState {
    id: u64,
    dir: PathBuf,
    manifest: Manifest,
    events: Option<File>,
}

struct OpenSegment {
    generation: u64,
    session_id: u64,
    segment_index: u32,
    writers: Vec<Option<WavWriter>>,
    write_error: bool,
    stopped: Option<StopReason>,
    dropped_at_start: u64,
}

struct Recorder {
    root: PathBuf,
    consumers: Vec<HopConsumer>,
    shared: Arc<Shared>,
    session: Option<SessionState>,
    open: Option<OpenSegment>,
    queue: VecDeque<Command>,
    shutdown: bool,
}

fn run_recorder(
    root: PathBuf,
    consumers: Vec<HopConsumer>,
    rx: mpsc::Receiver<Command>,
    shared: Arc<Shared>,
) {
    let mut recorder = Recorder {
        root,
        consumers,
        shared,
        session: None,
        open: None,
        queue: VecDeque::new(),
        shutdown: false,
    };
    loop {
        while let Ok(command) = rx.try_recv() {
            recorder.queue.push_back(command);
        }
        recorder.service_commands();
        let drained = recorder.drain_open();
        if recorder
            .open
            .as_ref()
            .is_some_and(|open| open.stopped.is_some())
            && !recorder.has_pending_open_generation()
        {
            recorder.finalize_open();
            continue;
        }
        if recorder.shutdown && recorder.open.is_none() && recorder.queue.is_empty() {
            recorder.close_session(StopReason::Shutdown);
            break;
        }
        if recorder.open.is_none() && recorder.queue.is_empty() {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(command) => recorder.queue.push_back(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => recorder.shutdown = true,
            }
        } else if !drained && !recorder.has_pending_open_generation() {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(command) => recorder.queue.push_back(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => recorder.shutdown = true,
            }
        }
    }
    if recorder.open.is_some() {
        if let Some(open) = recorder.open.as_mut() {
            open.stopped.get_or_insert(StopReason::Shutdown);
        }
        while recorder.has_pending_open_generation() {
            recorder.drain_open();
            std::thread::sleep(Duration::from_millis(2));
        }
        recorder.finalize_open();
    }
}

impl Recorder {
    fn service_commands(&mut self) {
        loop {
            let Some(front) = self.queue.front() else {
                break;
            };
            match front {
                Command::Close(_) => {
                    if self.open.is_some() {
                        break;
                    }
                    let Some(Command::Close(close)) = self.queue.pop_front() else {
                        unreachable!();
                    };
                    if self
                        .session
                        .as_ref()
                        .is_some_and(|s| s.id == close.session_id)
                    {
                        self.close_session(close.reason);
                    }
                }
                Command::Start(_) => {
                    if self.open.is_some() {
                        break;
                    }
                    let Some(Command::Start(start)) = self.queue.pop_front() else {
                        unreachable!();
                    };
                    self.open_segment(start);
                }
                Command::Stop(_) => {
                    let Some(open) = self.open.as_ref() else {
                        self.queue.pop_front();
                        continue;
                    };
                    let generation = open.generation;
                    let matches =
                        matches!(front, Command::Stop(stop) if stop.generation == generation);
                    if matches {
                        let Some(Command::Stop(stop)) = self.queue.pop_front() else {
                            unreachable!();
                        };
                        if let Some(open) = self.open.as_mut() {
                            open.stopped.get_or_insert(stop.reason);
                        }
                        break;
                    }
                    let stale =
                        matches!(front, Command::Stop(stop) if stop.generation < generation);
                    if stale {
                        self.queue.pop_front();
                    } else {
                        break;
                    }
                }
                Command::State(event) => {
                    let open_generation = self.open.as_ref().map(|open| open.generation);
                    if open_generation == Some(event.generation) {
                        let Some(Command::State(event)) = self.queue.pop_front() else {
                            unreachable!();
                        };
                        self.write_event(&event);
                    } else if open_generation.is_none_or(|gen| event.generation < gen) {
                        self.queue.pop_front();
                    } else {
                        break;
                    }
                }
                Command::Shutdown => {
                    self.shutdown = true;
                    self.queue.pop_front();
                    if let Some(open) = self.open.as_mut() {
                        open.stopped.get_or_insert(StopReason::Shutdown);
                    }
                }
            }
        }
    }

    fn create_session(&mut self, session_id: u64, started_unix_ms: u64) -> bool {
        self.shared.bytes_written.store(0, Ordering::Relaxed);
        let Ok((_name, dir)) = create_session_dir(&self.root) else {
            return false;
        };
        let manifest = Manifest {
            schema: 2,
            session_id,
            created_utc: format_utc(started_unix_ms, true),
            completed_utc: None,
            status: "recording",
            reason: None,
            sample_rate: SAMPLE_RATE,
            channels: 1,
            sample_format: "f32le",
            segments: Vec::new(),
        };
        let events = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dir.join("events.jsonl"))
            .ok();
        if let Ok(mut current) = self.shared.session_dir.lock() {
            *current = Some(dir.clone());
        }
        self.session = Some(SessionState {
            id: session_id,
            dir,
            manifest,
            events,
        });
        self.write_manifest();
        true
    }

    fn close_session(&mut self, reason: StopReason) {
        if let Some(session) = self.session.as_mut() {
            if session.manifest.status != "incomplete" {
                session.manifest.status = if reason == StopReason::WriteError {
                    "incomplete"
                } else {
                    "completed"
                };
            }
            session.manifest.reason = Some(reason.as_str());
            session.manifest.completed_utc = Some(format_utc(unix_ms(), true));
            self.write_manifest();
        }
        self.session = None;
    }

    fn open_segment(&mut self, start: StartCommand) {
        let needs_session =
            start.new_session || self.session.as_ref().map(|s| s.id) != Some(start.session_id);
        if needs_session {
            if self.session.is_some() {
                self.close_session(StopReason::Replaced);
            }
            if !self.create_session(start.session_id, start.started_unix_ms) {
                self.open = Some(OpenSegment {
                    generation: start.generation,
                    session_id: start.session_id,
                    segment_index: start.segment_index,
                    writers: Vec::new(),
                    write_error: true,
                    stopped: Some(StopReason::WriteError),
                    dropped_at_start: self.shared.dropped.load(Ordering::Relaxed),
                });
                return;
            }
        }

        let Some(session) = self.session.as_mut() else {
            return;
        };
        let segment_dir_name = format!("segment-{:03}", start.segment_index);
        let segment_dir = session.dir.join(&segment_dir_name);
        let mut write_error = fs::create_dir(&segment_dir).is_err();
        let started_utc = format_utc(start.started_unix_ms, true);
        let mut writers = Vec::with_capacity(start.taps.len());
        let mut taps = Vec::with_capacity(start.taps.len());
        for spec in &start.taps {
            let writer = if write_error {
                None
            } else {
                match WavWriter::create(&segment_dir.join(&spec.file)) {
                    Ok(writer) => Some(writer),
                    Err(_) => {
                        write_error = true;
                        None
                    }
                }
            };
            writers.push(writer);
            taps.push(TapManifest::from(spec));
        }
        if write_error {
            for writer in writers.iter_mut() {
                if let Some(writer) = writer.take() {
                    let _ = writer.finalize();
                }
            }
            let _ = fs::remove_dir_all(&segment_dir);
        }
        session.manifest.segments.push(SegmentManifest {
            index: start.segment_index,
            dir: segment_dir_name,
            started_utc,
            completed_utc: None,
            status: if write_error {
                "incomplete"
            } else {
                "recording"
            },
            reason: write_error.then_some(StopReason::WriteError.as_str()),
            stream_epoch: start.stream_epoch,
            dropped_hops: 0,
            taps,
            chain: start.chain,
        });
        session.manifest.status = if write_error {
            "incomplete"
        } else {
            "recording"
        };
        session.manifest.completed_utc = None;
        session.manifest.reason = write_error.then_some(StopReason::WriteError.as_str());
        self.write_manifest();
        self.open = Some(OpenSegment {
            generation: start.generation,
            session_id: start.session_id,
            segment_index: start.segment_index,
            writers,
            write_error,
            stopped: write_error.then_some(StopReason::WriteError),
            dropped_at_start: self.shared.dropped.load(Ordering::Relaxed),
        });
    }

    fn drain_open(&mut self) -> bool {
        let Some(open) = self.open.as_mut() else {
            return false;
        };
        let generation = open.generation;
        let mut wrote = false;
        for (index, consumer) in self.consumers.iter_mut().enumerate() {
            loop {
                let front_generation = match consumer.consumer.peek() {
                    Ok(hop) => hop.generation,
                    Err(_) => break,
                };
                if front_generation < generation {
                    let _ = consumer.consumer.pop();
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                    wrote = true;
                    continue;
                }
                if front_generation > generation {
                    break;
                }
                let Ok(hop) = consumer.consumer.pop() else {
                    break;
                };
                wrote = true;
                if open.write_error {
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let writer = open.writers.get_mut(index).and_then(Option::as_mut);
                let Some(writer) = writer else {
                    open.write_error = true;
                    open.stopped.get_or_insert(StopReason::WriteError);
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                if writer.write_hop(&hop.samples).is_err() {
                    open.write_error = true;
                    open.stopped.get_or_insert(StopReason::WriteError);
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.shared
                        .bytes_written
                        .fetch_add((HOP_SAMPLES * 4) as u64, Ordering::Relaxed);
                }
            }
        }
        wrote
    }

    fn has_pending_open_generation(&mut self) -> bool {
        let Some(open) = self.open.as_ref() else {
            return false;
        };
        let generation = open.generation;
        self.consumers.iter_mut().any(
            |consumer| matches!(consumer.consumer.peek(), Ok(hop) if hop.generation == generation),
        )
    }

    fn finalize_open(&mut self) {
        let Some(open) = self.open.take() else {
            return;
        };
        let reason = open.stopped.unwrap_or(StopReason::Shutdown);
        let mut finalize_error = false;
        let mut tap_frames = Vec::with_capacity(open.writers.len());
        for writer in open.writers {
            match writer {
                Some(writer) => match writer.finalize() {
                    Ok(frames) => tap_frames.push(frames),
                    Err(_) => {
                        finalize_error = true;
                        tap_frames.push(0);
                    }
                },
                None => tap_frames.push(0),
            }
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let incomplete = open.write_error || finalize_error;
        let dropped = self
            .shared
            .dropped
            .load(Ordering::Relaxed)
            .saturating_sub(open.dropped_at_start);
        if let Some(segment) = session
            .manifest
            .segments
            .iter_mut()
            .find(|segment| segment.index == open.segment_index)
        {
            segment.status = if incomplete { "incomplete" } else { "complete" };
            segment.reason = Some(reason.as_str());
            segment.completed_utc = Some(format_utc(unix_ms(), true));
            segment.dropped_hops = dropped;
            for (tap, frames) in segment.taps.iter_mut().zip(tap_frames) {
                tap.frames = frames;
            }
        }
        let terminal =
            incomplete || matches!(reason, StopReason::Shutdown | StopReason::WriteError);
        if terminal {
            session.manifest.status = if incomplete {
                "incomplete"
            } else {
                "completed"
            };
            session.manifest.reason = Some(if incomplete {
                StopReason::WriteError.as_str()
            } else {
                reason.as_str()
            });
            session.manifest.completed_utc = Some(format_utc(unix_ms(), true));
        } else {
            // The armed switch owns the session directory: a stream ending or
            // a segment boundary leaves it open for the next stream/segment.
            session.manifest.status = "armed";
            session.manifest.reason = None;
            session.manifest.completed_utc = None;
        }
        let _ = open.session_id;
        self.write_manifest();
        if terminal {
            self.session = None;
        }
    }

    fn write_manifest(&self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Ok(json) = serde_json::to_string_pretty(&session.manifest) else {
            return;
        };
        let target = session.dir.join("manifest.json");
        let temp = session.dir.join("manifest.json.tmp");
        if fs::write(&temp, json).is_err() {
            return;
        }
        if fs::rename(&temp, &target).is_err() {
            let _ = fs::remove_file(&target);
            let _ = fs::rename(&temp, &target);
        }
    }

    fn write_event(&mut self, event: &StateCommand) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(events) = session.events.as_mut() else {
            return;
        };
        let line = EventLine {
            segment: event.segment_index,
            sample: event.sample,
            nodes: event.nodes.clone(),
        };
        if let Ok(json) = serde_json::to_string(&line) {
            let _ = writeln!(events, "{json}");
            let _ = events.flush();
        }
    }
}

/// Streaming 48 kHz mono 32-bit float WAV writer. Headers are refreshed at
/// checkpoints and on finalize, so an interrupted file remains playable.
struct WavWriter {
    file: File,
    frames: u64,
}

impl WavWriter {
    fn create(path: &Path) -> io::Result<Self> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(&wav_header(0))?;
        Ok(Self { file, frames: 0 })
    }

    fn write_hop(&mut self, hop: &[f32; HOP_SAMPLES]) -> io::Result<()> {
        let mut bytes = [0u8; HOP_SAMPLES * 4];
        for (out, sample) in bytes.chunks_exact_mut(4).zip(hop.iter()) {
            out.copy_from_slice(&sample.to_le_bytes());
        }
        self.file.write_all(&bytes)?;
        self.frames = self.frames.saturating_add(HOP_SAMPLES as u64);
        if self.frames % (HOP_SAMPLES as u64 * CHECKPOINT_HOPS) == 0 {
            self.checkpoint()?;
        }
        Ok(())
    }

    fn checkpoint(&mut self) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&wav_header(self.frames))?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.flush()
    }

    fn finalize(mut self) -> io::Result<u64> {
        self.checkpoint()?;
        self.file.sync_all()?;
        Ok(self.frames)
    }
}

fn wav_header(frames: u64) -> [u8; 58] {
    let data_bytes = frames.saturating_mul(4).min(u32::MAX as u64) as u32;
    let sample_frames = frames.min(u32::MAX as u64) as u32;
    let mut header = [0u8; 58];
    header[..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&(50u32.saturating_add(data_bytes)).to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&18u32.to_le_bytes());
    header[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
    header[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(SAMPLE_RATE * 4).to_le_bytes());
    header[32..34].copy_from_slice(&4u16.to_le_bytes());
    header[34..36].copy_from_slice(&32u16.to_le_bytes());
    header[36..38].copy_from_slice(&0u16.to_le_bytes()); // cbSize
    header[38..42].copy_from_slice(b"fact");
    header[42..46].copy_from_slice(&4u32.to_le_bytes());
    header[46..50].copy_from_slice(&sample_frames.to_le_bytes());
    header[50..54].copy_from_slice(b"data");
    header[54..58].copy_from_slice(&data_bytes.to_le_bytes());
    header
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// `YYYY-MM-DDTHH-MM-SS.mmmZ` for directories, or colons for ISO timestamps.
fn format_utc(ms: u64, iso_colons: bool) -> String {
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (hour, minute, second) = (sod / 3600, (sod / 60) % 60, sod % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    let sep = if iso_colons { ':' } else { '-' };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}{sep}{minute:02}{sep}{second:02}.{millis:03}Z")
}

fn create_session_dir(root: &Path) -> io::Result<(String, PathBuf)> {
    fs::create_dir_all(root)?;
    let stamp = format_utc(unix_ms(), false);
    for attempt in 0..10_000u32 {
        let name = if attempt == 0 {
            stamp.clone()
        } else {
            format!("{stamp}-{attempt:02}")
        };
        let path = root.join(&name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok((name, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many recording sessions in the same millisecond",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_formats_directories_and_iso_timestamps() {
        let ms = 1_767_115_331_234; // 2025-12-30T17:22:11.234Z
        assert_eq!(format_utc(ms, false), "2025-12-30T17-22-11.234Z");
        assert_eq!(format_utc(ms, true), "2025-12-30T17:22:11.234Z");
    }

    #[test]
    fn session_directories_never_collide() {
        let root = std::env::temp_dir().join(format!("palmpad-sessions-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut names = std::collections::HashSet::new();
        for _ in 0..24 {
            let (name, path) = create_session_dir(&root).unwrap();
            assert!(path.is_dir());
            assert!(names.insert(name), "duplicate session directory");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn float_wav_header_and_checkpoint_are_readable() {
        let dir = std::env::temp_dir().join(format!("palmpad-wav-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tap.wav");
        let writer = WavWriter::create(&path).expect("wav");
        let mut writer = writer;
        for _ in 0..CHECKPOINT_HOPS {
            writer.write_hop(&[0.25; HOP_SAMPLES]).unwrap();
        }
        let header = fs::read(&path).unwrap();
        assert_eq!(&header[..4], b"RIFF");
        assert_eq!(u16::from_le_bytes([header[20], header[21]]), 3);
        let fact_frames = u32::from_le_bytes(header[46..50].try_into().unwrap());
        assert_eq!(fact_frames, (CHECKPOINT_HOPS * HOP_SAMPLES as u64) as u32);
        let data_len = u32::from_le_bytes(header[54..58].try_into().unwrap());
        assert_eq!(data_len, fact_frames * 4);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn latency_change_splits_segment_with_updated_manifest_latency() {
        let root = std::env::temp_dir().join(format!(
            "palmpad-latency-split-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let (mut taps, handle) = recorder_pair(root.clone());
        taps.set_armed(true);
        let layout = [StageKind::Denoise];
        let hop = [0.1f32; HOP_SAMPLES];

        // Segment 1: nnnoiseless (480 samples).
        let n1 = [NodeView {
            enabled: true,
            bypassed: false,
            latency_samples: 480,
        }];
        assert!(taps.begin_hop(1, &layout, &n1));
        taps.push(0, &hop);
        taps.push_node(0, &hop);
        taps.push_output(&hop);
        taps.finish_hop(&n1);

        // Segment 2: DeepFilterNet3 (1440 samples) must split the segment.
        let n2 = [NodeView {
            enabled: true,
            bypassed: false,
            latency_samples: 1440,
        }];
        assert!(taps.begin_hop(1, &layout, &n2));
        taps.push(0, &hop);
        taps.push_node(0, &hop);
        taps.push_output(&hop);
        taps.finish_hop(&n2);

        taps.end_stream(1, StopReason::StreamEnded);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let session_dir = loop {
            if let Some(dir) = handle.status().session_dir {
                break dir;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "writer thread did not publish session_dir in time"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        handle.shutdown();

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(session_dir.join("manifest.json")).unwrap()).unwrap();
        let segments = manifest["segments"].as_array().expect("segments");
        assert_eq!(
            segments.len(),
            2,
            "latency change must split recording segment"
        );
        assert_eq!(segments[0]["reason"], "chain_changed");
        assert_eq!(segments[0]["taps"][1]["latency_samples"], 480);
        assert_eq!(segments[1]["taps"][1]["latency_samples"], 1440);
        let _ = fs::remove_dir_all(&root);
    }
}
