//! The SAM 3 worker thread: it owns the model and the last encoded photo, and runs every
//! request (load, render the model input, encode, clicks, descriptions, detail passes) in
//! turn. The session only sends jobs and receives outcomes over channels, so no thread ever
//! waits on a lock the model holds, and the UI thread never runs the model.
//!
//! Every job runs under `catch_unwind`: a panic inside candle becomes an error outcome, drops
//! the (possibly inconsistent) model and leaves the worker ready for the next job. The busy
//! counters are decremented by drop guards, so they can't stay stuck. The model is unloaded
//! after [`IDLE_UNLOAD`] without requests (it holds several GB).
//!
//! Where the model runs ([`Placement`]): on macOS candle runs all of it on the GPU through Metal.
//! Elsewhere candle runs on the CPU, and the backbone (most of the work) on the GPU with
//! `lightcraft-gpu`'s wgpu kernels, unless the GPU is switched off (`LIGHTCRAFT_GPU=0`,
//! `LIGHTCRAFT_GPU_BACKEND=off`, or Settings ▸ Performance ▸ Use the GPU for rendering, as for AI
//! Denoise and faces); a GPU that can't be used or fails on a photo leaves the backbone to the CPU.
//! Settings ▸ Performance ▸ AI masks ▸ CPU ([`Job::cpu`]) puts all of it on the CPU, on every
//! platform, and so do `LIGHTCRAFT_GPU=0` and `LIGHTCRAFT_GPU_BACKEND=off` (macOS included, as
//! for AI Denoise and the face models).
//!
//! Where candle runs the model on the GPU (Metal on macOS), a job that fails there (a panic or an
//! error from candle, e.g. a kernel the GPU's compiler can't build, issue #1974) frees the model
//! and runs once more on the CPU. When that works, the model stays on the CPU for the rest of the
//! session and the job's outcome says so; when it fails too, the GPU wasn't the cause and the next
//! job uses it again. (The wgpu backbone elsewhere falls back to candle by itself, part by part.)
//! [`Backend`] tells the session where it ran and how long the last photo took.

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lightcraft_develop::SegMask;
use lightcraft_segment::{
    BackboneAccel, Device, Encoded, OpenMasks, Sam3, WeightReader,
    ben2::BEN2_MASK_SIDE,
    eomt::{EOMT_MASK_SIDE, EomtEncoded, PromptMatch, classify_prompt},
    owlv2::OwlEncoded,
    remote::{self, Operation, Request, text_logits},
    sam2::{SAM2_MASK_SIDE, Sam2Encoded},
};

use super::{Input, Prompt, Tag};
use crate::media::RenderJob;

/// Unload the model after this long without a request.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(10 * 60);

/// What to compute.
#[derive(Clone)]
pub enum Kind {
    /// Load the model and encode the photo (so the first click is fast).
    Prepare,
    Clicks(Vec<lightcraft_segment::Click>),
    Text(String),
    /// Built-in automatic AI mask (`Subject`, `Sky`, `Background`).
    Auto(super::AutoKind),
    /// The photo's subject among its people and animals (`Sam3::segment_subject`); `focus`: where
    /// the camera focused (normalized), when the file records it. No result: the subject is
    /// something else.
    Subject {
        focus: Option<(f32, f32)>,
    },
    /// A zoomed-in pass over `region` (normalized) of the photo, rendered by the job's `render`.
    Detail {
        prompt: Prompt,
        region: [f64; 4],
        coarse: Option<SegMask>,
    },
    /// Panics (tests of the worker's recovery).
    #[cfg(test)]
    Panic,
    /// Fails like the model on a GPU that can't run it (a panic or a candle error), and
    /// succeeds on the CPU (tests of the CPU fallback).
    #[cfg(test)]
    FailOnGpu {
        panic: bool,
    },
}

/// One request.
pub struct Job {
    /// The model folder.
    pub dir: PathBuf,
    /// Open Apache-2.0 / MIT stack folders (`SAM 2.1 Large` + `BEN2` + `EoMT` + `OWLv2`), when configured.
    pub open_dirs: Option<super::OpenDirs>,
    /// The user chose the CPU for SAM 3 (Settings ▸ Performance ▸ AI masks).
    pub cpu: bool,
    /// Which photo and look the request is about (the encode cache's key).
    pub key: u64,
    /// Renders the model input when the cache doesn't hold `key` (always for a detail pass).
    pub render: Option<RenderJob>,
    /// The photo's file, when it is missing on disk (for a clearer error if rendering fails).
    pub missing: Option<String>,
    pub kind: Kind,
    pub tag: Tag,
    pub reply: mpsc::Sender<Outcome>,
}

/// A finished request: the segmentation (`None`: nothing selected / nothing to report).
pub struct Outcome {
    pub tag: Tag,
    pub result: Result<Option<SegMask>, String>,
    /// A newer request for the same selection came in; this one was skipped.
    pub superseded: bool,
    /// Something the user should know besides the result ([`GPU_FAILED`]).
    pub notice: Option<String>,
}

/// The notice of the job after which the model runs on the CPU.
pub const GPU_FAILED: &str =
    "The GPU couldn't run the AI mask model, so it runs on the CPU until LightCraft restarts (slower). Details are in the log.";

/// Why a job failed.
#[derive(Debug)]
enum Failure {
    /// The model failed (a candle error, or a panic): on the GPU, the CPU may run it.
    Model(String),
    /// Anything else (no model files, the photo, a remote worker): another device won't help.
    Other(String),
}

impl Failure {
    fn message(self) -> String {
        match self {
            Failure::Model(m) | Failure::Other(m) => m,
        }
    }
}

impl From<String> for Failure {
    fn from(m: String) -> Self {
        Failure::Other(m)
    }
}

impl From<&str> for Failure {
    fn from(m: &str) -> Self {
        Failure::Other(m.into())
    }
}

impl From<lightcraft_segment::Error> for Failure {
    fn from(e: lightcraft_segment::Error) -> Self {
        if matches!(e, lightcraft_segment::Error::Candle(_)) { Failure::Model(e.to_string()) } else { Failure::Other(e.to_string()) }
    }
}

/// Counters the session reads without locking.
#[derive(Default)]
pub struct Shared {
    /// Requests other than detail passes, queued or running.
    pub pending: AtomicUsize,
    /// Detail passes queued or running.
    pub detail: AtomicUsize,
    /// The model is in memory.
    pub loaded: AtomicBool,
    /// Loading the model or encoding a photo right now (the slow parts).
    pub encoding: AtomicBool,
    /// Where the model runs and how long the last photo took.
    pub backend: Mutex<Backend>,
}

/// Where the model runs, and how long the last photo took (`segment.model.status` → `backend`,
/// Settings ▸ Performance ▸ AI masks).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Backend {
    /// What the backbone (the 32-layer ViT, most of the work) runs on: a GPU's name ("NVIDIA
    /// GeForce RTX 5070 (Vulkan)"), "Metal GPU" or "CPU". `None` until the model first loads.
    pub device: Option<String>,
    /// What runs the backbone: "wgpu" (LightCraft's GPU kernels) or "candle".
    pub runtime: Option<String>,
    /// What runs the rest (the necks and the click and text heads): "CPU" or "Metal GPU", with the parts the GPU
    /// accelerator runs ("CPU; the necks on the GPU").
    pub heads: Option<String>,
    /// Why the backbone runs on the CPU where it could use the GPU: the GPU is switched off, there
    /// is no usable one, or it failed on a photo.
    pub fallback: Option<String>,
    /// The last photo's backbone run, in milliseconds.
    pub encode_ms: Option<u64>,
    /// The last photo's whole analysis before the first click (backbone and click features), in
    /// milliseconds.
    pub analyze_ms: Option<u64>,
}

/// Where the model runs on this machine.
#[derive(Clone, Debug, PartialEq)]
enum Placement {
    /// All of it in candle on its best device (Metal on macOS).
    Best,
    /// The backbone on the GPU (wgpu), the rest in candle on the CPU.
    GpuBackbone,
    /// All of it in candle on the CPU: the CPU is chosen, or the GPU is switched off (why).
    Cpu(String),
}

/// Where the model runs, for candle's best device being the CPU (`best_is_cpu`), the GPU switched
/// off (`switched_off`: why) or not, and the CPU chosen in Settings (`cpu`) or not. The choice wins
/// on every platform; the GPU switches only govern the wgpu backbone (macOS keeps Metal).
fn placement(best_is_cpu: bool, switched_off: Option<String>, cpu: bool) -> Placement {
    match (cpu, best_is_cpu, switched_off) {
        (true, _, _) => Placement::Cpu(super::CPU_CHOSEN.into()),
        (false, false, _) => Placement::Best,
        (false, true, None) => Placement::GpuBackbone,
        (false, true, Some(why)) => Placement::Cpu(why),
    }
}

/// Where the model is to run now: [`placement`], unless candle's GPU failed on it this session (`failed`: why;
/// the CPU until LightCraft restarts) or the environment switches the GPU off (`LIGHTCRAFT_GPU=0`,
/// `LIGHTCRAFT_GPU_BACKEND=off`), which keeps it off Metal too.
fn wanted(best_is_cpu: bool, cpu: bool, failed: Option<&str>) -> Placement {
    if cpu {
        return placement(best_is_cpu, None, true);
    }
    if let Some(why) = failed {
        return Placement::Cpu(why.into());
    }
    if let Some(why) = lightcraft_gpu::env_off_reason() {
        return Placement::Cpu(why.into());
    }
    placement(best_is_cpu, lightcraft_gpu::switched_off(), false)
}

/// Whether a model loaded for `loaded` runs somewhere else than `wanted` (it must load again), candle's best device
/// being the CPU or not (`best_is_cpu`). Two reasons for the CPU are the same place, and so is candle's best device
/// when that is the CPU.
fn moves(loaded: &Placement, wanted: &Placement, best_is_cpu: bool) -> bool {
    #[derive(PartialEq)]
    enum Runs {
        Cpu,
        Metal,
        Wgpu,
    }
    let runs = |p: &Placement| match p {
        Placement::Best if best_is_cpu => Runs::Cpu,
        Placement::Best => Runs::Metal,
        Placement::GpuBackbone => Runs::Wgpu,
        Placement::Cpu(_) => Runs::Cpu,
    };
    runs(loaded) != runs(wanted)
}

/// Builds the GPU backbone from the checkpoint (`lightcraft_gpu::sam3::backbone`; tests use fakes).
type MakeAccel = fn(&WeightReader) -> Result<Box<dyn BackboneAccel>, String>;

/// Load the model in `dir` as `placement` says, on `best` (candle's best device).
fn load(dir: &Path, best: Device, placement: &Placement, make: MakeAccel) -> lightcraft_segment::Result<Sam3> {
    match placement {
        Placement::Best => Sam3::load_on(dir, best),
        Placement::Cpu(_) => Sam3::load_on(dir, Device::Cpu),
        Placement::GpuBackbone => Sam3::load_accelerated(dir, Device::Cpu, make),
    }
}

/// Note where the model `m`, just loaded for `placement`, runs.
fn note_loaded(shared: &Shared, m: &Sam3, placement: &Placement) {
    let mut b = shared.backend.lock().unwrap_or_else(PoisonError::into_inner);
    *b = Backend {
        device: Some(m.backbone_device()),
        runtime: Some(if m.accelerated() { "wgpu" } else { "candle" }.into()),
        heads: Some(m.heads_device()),
        fallback: match placement {
            Placement::Cpu(why) => Some(why.clone()),
            _ => m.backbone_fallback(),
        },
        encode_ms: None,
        analyze_ms: None,
    };
}

/// Note where the backbone ran a photo (it may have moved to the CPU on the way) and, when it
/// succeeded, how long it took (`encode`).
fn note_run(shared: &Shared, m: &Sam3, encode: Option<Duration>) {
    let mut b = shared.backend.lock().unwrap_or_else(PoisonError::into_inner);
    b.device = Some(m.backbone_device());
    b.runtime = Some(if m.accelerated() { "wgpu" } else { "candle" }.into());
    b.heads = Some(m.heads_device());
    if let Some(why) = m.backbone_fallback() {
        b.fallback = Some(why);
    }
    if let Some(d) = encode {
        b.encode_ms = Some(millis(d));
    }
}

/// Note where the backbone ran a detail pass (a zoomed-in region): not how long it took, since the last photo's
/// times are its whole analysis and the backbone run in it.
fn note_detail(shared: &Shared, m: &Sam3) {
    note_run(shared, m, None);
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Decrements a counter when dropped (also when unwinding).
struct Done<'a>(&'a AtomicUsize);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        let _ = self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(1)));
    }
}

/// Sets a flag while alive.
struct Flag<'a>(&'a AtomicBool);

impl<'a> Flag<'a> {
    fn raise(f: &'a AtomicBool) -> Self {
        f.store(true, Ordering::SeqCst);
        Flag(f)
    }
}

impl Drop for Flag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The session's handle on the worker thread (started on the first request, restarted if it
/// ever ends).
#[derive(Default)]
pub struct Worker {
    tx: Option<mpsc::Sender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub shared: Arc<Shared>,
}

impl Worker {
    fn counter(&self, job: &Job) -> &AtomicUsize {
        if matches!(job.kind, Kind::Detail { .. }) { &self.shared.detail } else { &self.shared.pending }
    }

    /// Whether the thread has ended (it never should); its counters are then meaningless.
    fn dead(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| t.is_finished())
    }

    pub fn pending(&self) -> usize {
        if self.dead() { 0 } else { self.shared.pending.load(Ordering::SeqCst) }
    }

    pub fn detail(&self) -> usize {
        if self.dead() { 0 } else { self.shared.detail.load(Ordering::SeqCst) }
    }

    pub fn encoding(&self) -> bool {
        !self.dead() && self.shared.encoding.load(Ordering::SeqCst)
    }

    pub fn loaded(&self) -> bool {
        !self.dead() && self.shared.loaded.load(Ordering::SeqCst)
    }

    /// Where the model runs (ran, once unloaded) and how long the last photo took.
    pub fn backend(&self) -> Backend {
        self.shared.backend.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Queue `job`; returns at once.
    pub fn submit(&mut self, job: Job) -> Result<(), String> {
        if self.dead() {
            // a thread that ended took its counters' meaning with it
            self.tx = None;
            self.thread = None;
            self.shared = Arc::new(Shared::default());
        }
        self.counter(&job).fetch_add(1, Ordering::SeqCst);
        let job = match &self.tx {
            Some(tx) => match tx.send(job) {
                Ok(()) => return Ok(()),
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        // (re)start the thread
        let (tx, rx) = mpsc::channel();
        let shared = self.shared.clone();
        match std::thread::Builder::new().name("sam3".into()).spawn(move || run(&rx, &shared, IDLE_UNLOAD, lightcraft_segment::GPU_BUILD)) {
            Ok(t) => {
                self.thread = Some(t);
                self.tx = Some(tx.clone());
                tx.send(job).map_err(|_| "the AI mask worker stopped".to_string())
            }
            Err(e) => {
                let _ = self.counter(&job).try_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(1)));
                Err(format!("could not start the AI mask worker: {e}"))
            }
        }
    }
}

enum LoadedModel {
    Sam3(PathBuf, Box<Sam3>),
    Open(super::OpenDirs, Box<OpenMasks>),
}

enum LoadedEncoded {
    Sam3(Encoded),
    Open {
        rgb: Vec<u8>,
        w: usize,
        h: usize,
        sam2: Option<Sam2Encoded>,
        ben2: Option<Option<Vec<f32>>>,
        eomt: Option<EomtEncoded>,
        owlv2: Option<OwlEncoded>,
    },
}

/// The model and the last encoded photo.
#[derive(Default)]
struct State {
    model: Option<LoadedModel>,
    /// Where the model was loaded to run, and whether candle's best device was the CPU then.
    placement: Option<(Placement, bool)>,
    cache: Option<(u64, LoadedEncoded)>,
    remote: Option<remote::Client>,
}

/// Whether `later` makes `job` pointless (it asks for the same selection again).
fn supersedes(later: &Job, job: &Job) -> bool {
    match (&later.tag, &job.tag) {
        (Tag::Prepare, Tag::Prepare) => later.key == job.key,
        (Tag::Clicks { photo: a, mask: am, comp: ac, .. }, Tag::Clicks { photo: b, mask: bm, comp: bc, .. }) => (a, am, ac) == (b, bm, bc),
        (Tag::Detail { photo: a, mask: am, comp: ac, .. }, Tag::Detail { photo: b, mask: bm, comp: bc, .. }) => (a, am, ac) == (b, bm, bc),
        _ => false,
    }
}

/// The worker's loop. `metal`: candle may run the model on a GPU here (macOS), so a job that fails is retried on
/// the CPU.
fn run(rx: &mpsc::Receiver<Job>, shared: &Shared, idle: Duration, metal: bool) {
    let mut state = State::default();
    // why the model runs on the CPU for the rest of the session: it failed on the GPU and works on the CPU
    let mut gpu_failed: Option<String> = None;
    let mut queue: VecDeque<Job> = VecDeque::new();
    loop {
        if queue.is_empty() {
            match rx.recv_timeout(idle) {
                Ok(j) => queue.push_back(j),
                Err(RecvTimeoutError::Timeout) => {
                    if state.model.is_some() || state.remote.is_some() {
                        state = State::default();
                        shared.loaded.store(false, Ordering::SeqCst);
                        log::info!("SAM 3 unloaded after {} minutes without use", idle.as_secs() / 60);
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        while let Ok(j) = rx.try_recv() {
            queue.push_back(j);
        }
        let Some(mut job) = queue.pop_front() else { continue };
        let is_detail = matches!(job.kind, Kind::Detail { .. });
        // counts the job as pending until just before its reply goes out: a caller woken by the
        // reply must not still see the worker busy with it
        let done = Done(if is_detail { &shared.detail } else { &shared.pending });
        if queue.iter().any(|later| supersedes(later, &job)) {
            drop(done);
            let _ = job.reply.send(Outcome { tag: job.tag, result: Ok(None), superseded: true, notice: None });
            continue;
        }
        // on candle's GPU: what a retry on the CPU needs (running the job takes them)
        let on_gpu = metal && gpu_failed.is_none() && !job.cpu && lightcraft_gpu::env_off_reason().is_none() && remote::configured().is_none();
        let retry = on_gpu.then(|| (job.kind.clone(), job.render.clone()));
        let mut result = attempt(&mut state, shared, &mut job, gpu_failed.as_deref());
        let mut notice = None;
        let failed_why = match &result {
            Err(Failure::Model(why)) => Some(why.clone()),
            _ => None,
        };
        if let (Some(why), Some((kind, render))) = (failed_why, retry) {
            // the GPU may be the cause (e.g. a kernel its compiler can't build, issue #1974): free
            // the model there and try once on the CPU
            log::warn!("SAM 3 failed on the GPU ({why}); trying the CPU");
            state = State::default();
            (job.kind, job.render) = (kind, render);
            let reason = format!("the GPU couldn't run it ({why}); the CPU until LightCraft restarts");
            match attempt(&mut state, shared, &mut job, Some(&reason)) {
                Ok(r) => {
                    log::warn!("SAM 3 runs on the CPU from now on: it failed on the GPU and works on the CPU");
                    gpu_failed = Some(reason);
                    notice = Some(GPU_FAILED.to_string());
                    result = Ok(r);
                }
                Err(e) => {
                    // the CPU fails too, so the GPU isn't the cause: the next job uses it again
                    log::warn!("SAM 3 failed on the CPU too: {}", e.message());
                    state = State::default();
                }
            }
        }
        let result = result.map_err(Failure::message);
        if result.is_err() && !is_detail {
            state.cache = None;
        }
        shared.loaded.store(state.model.is_some() || state.remote.is_some(), Ordering::SeqCst);
        drop(done);
        let _ = job.reply.send(Outcome { tag: job.tag, result, superseded: false, notice });
    }
}

/// Run `job`, on the CPU when `failed` says the GPU failed this session. A panic is a [`Failure::Model`] and drops
/// what the model kept.
fn attempt(state: &mut State, shared: &Shared, job: &mut Job, failed: Option<&str>) -> Result<Option<SegMask>, Failure> {
    match std::panic::catch_unwind(AssertUnwindSafe(|| run_job(state, shared, job, failed))) {
        Ok(r) => r,
        Err(p) => {
            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            log::error!("SAM 3 panicked: {why}");
            // don't trust what the model kept: load it again next time
            *state = State::default();
            Err(Failure::Model("the AI model failed unexpectedly (it will be reloaded on the next try)".into()))
        }
    }
}

/// The model for `dir`, loading it when needed (and again when the GPU was switched on or off, or
/// the CPU chosen or not: `cpu`; `failed`: the GPU failed this session, see [`wanted`]).
fn model<'a>(state: &'a mut State, shared: &Shared, dir: &Path, cpu: bool, failed: Option<&str>) -> Result<&'a mut Sam3, Failure> {
    let now = state.placement.as_ref().map(|(_, best_is_cpu)| wanted(*best_is_cpu, cpu, failed));
    let stale = state.placement.as_ref().zip(now.as_ref()).is_some_and(|((p, best_is_cpu), now)| moves(p, now, *best_is_cpu));
    if let (false, Some((p, _)), Some(now)) = (stale, state.placement.as_mut(), now) {
        // the same device for another reason (the choice, a GPU switch): the model stays, the reason it shows changes
        if *p != now {
            shared.backend.lock().unwrap_or_else(PoisonError::into_inner).fallback = match &now {
                Placement::Cpu(why) => Some(why.clone()),
                _ => None,
            };
            *p = now;
        }
    }
    if stale || !matches!(&state.model, Some(LoadedModel::Sam3(d, _)) if d == dir) {
        state.model = None;
        state.placement = None;
        state.cache = None;
        let _busy = Flag::raise(&shared.encoding);
        let t = web_time::Instant::now();
        // with the CPU chosen (or forced) candle's best device isn't asked for (on macOS that sets up Metal):
        // it counts as Metal on macOS and the CPU elsewhere when the choice changes back
        let skip = cpu || failed.is_some() || lightcraft_gpu::env_off_reason().is_some();
        let best = if skip { Device::Cpu } else { lightcraft_segment::best_device() };
        let best_is_cpu = if skip { !cfg!(target_os = "macos") } else { best.is_cpu() };
        let placement = wanted(best_is_cpu, cpu, failed);
        let m = load(dir, best, &placement, lightcraft_gpu::sam3::backbone)?;
        log::info!("SAM 3 loaded in {:?}: the backbone on the {}, the rest on the {}", t.elapsed(), m.backbone_device(), m.heads_device());
        note_loaded(shared, &m, &placement);
        state.model = Some(LoadedModel::Sam3(dir.to_path_buf(), Box::new(m)));
        state.placement = Some((placement, best_is_cpu));
        shared.loaded.store(true, Ordering::SeqCst);
    }
    match state.model.as_mut() {
        Some(LoadedModel::Sam3(_, m)) => Ok(m),
        _ => Err("the model did not load".into()),
    }
}

fn note_open_loaded(shared: &Shared, device: &Device, placement: &Placement) {
    let dev = lightcraft_segment::device_name(device);
    let mut b = shared.backend.lock().unwrap_or_else(PoisonError::into_inner);
    *b = Backend {
        device: Some(dev.clone()),
        runtime: Some("candle".into()),
        heads: Some(format!("SAM 2.1 Large + BEN2 + EoMT + OWLv2 ({dev})")),
        fallback: match placement {
            Placement::Cpu(why) => Some(why.clone()),
            _ => None,
        },
        encode_ms: None,
        analyze_ms: None,
    };
}

fn open_model<'a>(
    state: &'a mut State,
    shared: &Shared,
    dirs: &super::OpenDirs,
    cpu: bool,
    failed: Option<&str>,
) -> Result<&'a mut OpenMasks, Failure> {
    let now = state.placement.as_ref().map(|(_, best_is_cpu)| wanted(*best_is_cpu, cpu, failed));
    let stale = state.placement.as_ref().zip(now.as_ref()).is_some_and(|((p, best_is_cpu), now)| moves(p, now, *best_is_cpu));
    if let (false, Some((p, _)), Some(now)) = (stale, state.placement.as_mut(), now)
        && *p != now
    {
        shared.backend.lock().unwrap_or_else(PoisonError::into_inner).fallback = match &now {
            Placement::Cpu(why) => Some(why.clone()),
            _ => None,
        };
        *p = now;
    }
    if stale || !matches!(&state.model, Some(LoadedModel::Open(d, _)) if d == dirs) {
        if !lightcraft_segment::is_open_dir(&dirs.sam2, &dirs.ben2, &dirs.eomt, &dirs.owlv2) {
            return Err(lightcraft_segment::Error::Missing(dirs.sam2.clone()).into());
        }
        state.model = None;
        state.placement = None;
        state.cache = None;
        let skip = cpu || failed.is_some() || lightcraft_gpu::env_off_reason().is_some();
        let best = if skip { Device::Cpu } else { lightcraft_segment::best_device() };
        let best_is_cpu = if skip { !cfg!(target_os = "macos") } else { best.is_cpu() };
        let placement = wanted(best_is_cpu, cpu, failed);
        let dev = match &placement {
            Placement::Cpu(_) => Device::Cpu,
            Placement::Best | Placement::GpuBackbone => best,
        };
        note_open_loaded(shared, &dev, &placement);
        let mut open = OpenMasks::new(dirs.sam2.clone(), dirs.ben2.clone(), dirs.eomt.clone(), dirs.owlv2.clone(), dev);
        if !matches!(placement, Placement::Cpu(_)) {
            open = open.with_ben2_accel(Arc::new(lightcraft_gpu::ben2::accel)).with_eomt_accel(Arc::new(lightcraft_gpu::eomt::accel));
        }
        state.model = Some(LoadedModel::Open(dirs.clone(), Box::new(open)));
        state.placement = Some((placement, best_is_cpu));
        shared.loaded.store(true, Ordering::SeqCst);
    }
    match state.model.as_mut() {
        Some(LoadedModel::Open(_, m)) => Ok(m),
        _ => Err("the model did not load".into()),
    }
}

/// Render the model input.
fn render(job: &mut Job) -> Result<Input, String> {
    let r = job.render.take().ok_or("the photo is not available")?.run();
    let img = match r.rendered {
        Ok(r) => r.image,
        Err(e) => {
            return Err(match &job.missing {
                Some(path) => format!(
                    "This photo's file is missing (moved or deleted), so it can't be analyzed for AI masks: {path}. File → Find Missing Photos… can relink it."
                ),
                None => format!("couldn't render the photo for AI masks: {e}"),
            });
        }
    };
    let rgb = img.data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    Ok(Input { rgb, w: img.width, h: img.height })
}

/// The model and the encoded photo `job.key` (rendering and encoding it when needed).
fn encoded<'a>(state: &'a mut State, shared: &Shared, job: &mut Job, failed: Option<&str>) -> Result<(&'a mut Sam3, &'a mut Encoded), Failure> {
    model(state, shared, &job.dir, job.cpu, failed)?;
    if !matches!(&state.cache, Some((k, LoadedEncoded::Sam3(_))) if *k == job.key) {
        state.cache = None;
        let input = render(job)?;
        let _busy = Flag::raise(&shared.encoding);
        let Some(LoadedModel::Sam3(_, m)) = state.model.as_mut() else { return Err("the model did not load".into()) };
        let t = web_time::Instant::now();
        let enc = m.encode(&input.rgb, input.w, input.h);
        let encode = t.elapsed();
        note_run(shared, m, None);
        let mut enc = enc?;
        m.prepare_clicks(&mut enc)?;
        let analyze = t.elapsed();
        // both times together, once the whole analysis worked: never one photo's encoder with another's total
        {
            let mut b = shared.backend.lock().unwrap_or_else(PoisonError::into_inner);
            (b.encode_ms, b.analyze_ms) = (Some(millis(encode)), Some(millis(analyze)));
        }
        log::info!(
            "SAM 3 analyzed {}×{} in {analyze:?}: backbone {encode:?} on the {}, click features {:?} on the {}",
            input.w,
            input.h,
            m.backbone_device(),
            analyze.saturating_sub(encode),
            m.heads_device()
        );
        state.cache = Some((job.key, LoadedEncoded::Sam3(enc)));
    }
    match (state.model.as_mut(), state.cache.as_mut()) {
        (Some(LoadedModel::Sam3(_, m)), Some((_, LoadedEncoded::Sam3(e)))) => Ok((m, e)),
        _ => Err("the model is not ready".into()),
    }
}

fn open_cached<'a>(
    state: &'a mut State,
    shared: &Shared,
    job: &mut Job,
    dirs: &super::OpenDirs,
    failed: Option<&str>,
) -> Result<(&'a mut OpenMasks, &'a mut LoadedEncoded), Failure> {
    open_model(state, shared, dirs, job.cpu, failed)?;
    if !matches!(&state.cache, Some((k, LoadedEncoded::Open { .. })) if *k == job.key) {
        state.cache = None;
        let input = render(job)?;
        state.cache =
            Some((job.key, LoadedEncoded::Open { rgb: input.rgb, w: input.w, h: input.h, sam2: None, ben2: None, eomt: None, owlv2: None }));
    }
    match (state.model.as_mut(), state.cache.as_mut()) {
        (Some(LoadedModel::Open(_, m)), Some((_, e @ LoadedEncoded::Open { .. }))) => Ok((m, e)),
        _ => Err("the model is not ready".into()),
    }
}

fn remote_job(state: &mut State, shared: &Shared, job: &mut Job, endpoint: &str) -> Result<Option<SegMask>, String> {
    let _busy = Flag::raise(&shared.encoding);
    if state.remote.is_none() {
        state.remote = Some(remote::Client::connect(endpoint)?);
    }
    let client = state.remote.as_mut().ok_or("remote SAM unavailable")?;
    let mut region = None;
    let operation = match std::mem::replace(&mut job.kind, Kind::Prepare) {
        Kind::Prepare => Operation::Prepare,
        Kind::Text(text) => Operation::Text(text),
        Kind::Auto(auto) => match auto {
            super::AutoKind::Subject => Operation::Subject(None),
            super::AutoKind::Sky => Operation::Text("sky".into()),
            super::AutoKind::Background => Operation::Text("background".into()),
        },
        Kind::Subject { focus } => Operation::Subject(focus.map(|(x, y)| [x, y])),
        Kind::Clicks(clicks) => Operation::Clicks(clicks.iter().map(|c| [c.x, c.y, if c.positive { 1.0 } else { 0.0 }]).collect()),
        Kind::Detail { prompt, region: r, .. } => {
            region = Some(r);
            let (rw, rh) = (r[2] - r[0], r[3] - r[1]);
            if !(rw > 0.0 && rh > 0.0) {
                return Ok(None);
            }
            match prompt {
                Prompt::Text(text) => Operation::Text(text),
                Prompt::Clicks(clicks) => {
                    let inside: Vec<_> = clicks
                        .iter()
                        .map(|c| [((c.at.x - r[0]) / rw) as f32, ((c.at.y - r[1]) / rh) as f32, if c.include { 1.0 } else { 0.0 }])
                        .filter(|p| (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]))
                        .collect();
                    if !inside.iter().any(|p| p[2] == 1.0) {
                        return Ok(None);
                    }
                    Operation::Clicks(inside)
                }
            }
        }
        #[cfg(test)]
        Kind::Panic | Kind::FailOnGpu { .. } => return Err("test panic request".into()),
    };
    let input = if region.is_some() || client.key != Some(job.key) { render(job)? } else { Input { rgb: Vec::new(), w: 0, h: 0 } };
    let request = Request { width: input.w, height: input.h, temporary: region.is_some(), operation };
    let logits = client.request(&request, &input.rgb)?;
    if region.is_none() {
        client.key = Some(job.key);
    }
    Ok(logits.map(|l| match region {
        Some(r) => SegMask::from_logits_in(lightcraft_segment::MASK_SIDE, &l, r),
        None => SegMask::from_logits(lightcraft_segment::MASK_SIDE, &l),
    }))
}

fn record_open_timing(shared: &Shared, d: Duration) {
    let ms = millis(d);
    let mut b = shared.backend.lock().unwrap_or_else(PoisonError::into_inner);
    (b.encode_ms, b.analyze_ms) = (Some(ms), Some(ms));
}

fn ensure_sam2(m: &mut OpenMasks, cache: &mut LoadedEncoded, shared: &Shared) -> Result<(), Failure> {
    let LoadedEncoded::Open { rgb, w, h, sam2, .. } = cache else { return Err("invalid cache".into()) };
    if sam2.is_none() {
        let _busy = Flag::raise(&shared.encoding);
        let model = m.sam2()?;
        let t = web_time::Instant::now();
        let enc = model.encode(rgb, *w, *h)?;
        record_open_timing(shared, t.elapsed());
        *sam2 = Some(enc);
    }
    Ok(())
}

fn ensure_eomt(m: &mut OpenMasks, cache: &mut LoadedEncoded, shared: &Shared) -> Result<(), Failure> {
    let LoadedEncoded::Open { rgb, w, h, eomt, .. } = cache else { return Err("invalid cache".into()) };
    if eomt.is_none() {
        let _busy = Flag::raise(&shared.encoding);
        let model = m.eomt()?;
        let t = web_time::Instant::now();
        let enc = model.encode(rgb, *w, *h)?;
        record_open_timing(shared, t.elapsed());
        *eomt = Some(enc);
    }
    Ok(())
}

fn ensure_owlv2(m: &mut OpenMasks, cache: &mut LoadedEncoded, shared: &Shared) -> Result<(), Failure> {
    let LoadedEncoded::Open { rgb, w, h, owlv2, .. } = cache else { return Err("invalid cache".into()) };
    if owlv2.is_none() {
        let _busy = Flag::raise(&shared.encoding);
        let model = m.owlv2()?;
        let t = web_time::Instant::now();
        let enc = model.encode(rgb, *w, *h)?;
        record_open_timing(shared, t.elapsed());
        *owlv2 = Some(enc);
    }
    Ok(())
}

fn ensure_ben2<'a>(m: &mut OpenMasks, cache: &'a mut LoadedEncoded, shared: &Shared) -> Result<Option<&'a [f32]>, Failure> {
    let LoadedEncoded::Open { rgb, w, h, ben2, .. } = cache else { return Err("invalid cache".into()) };
    if ben2.is_none() {
        let _busy = Flag::raise(&shared.encoding);
        let model = m.ben2()?;
        let t = web_time::Instant::now();
        let pred = model.segment_subject(rgb, *w, *h)?;
        record_open_timing(shared, t.elapsed());
        *ben2 = Some(pred.map(|p| p.logits));
    }
    Ok(ben2.as_ref().and_then(|o| o.as_deref()))
}

fn open_text_owlv2(m: &mut OpenMasks, cache: &mut LoadedEncoded, shared: &Shared, text: &str) -> Result<Option<SegMask>, Failure> {
    ensure_sam2(m, cache, shared)?;
    ensure_owlv2(m, cache, shared)?;
    let LoadedEncoded::Open { sam2: Some(sam2_enc), owlv2: Some(owl_enc), .. } = cache else {
        return Err("invalid cache".into());
    };
    let (sam2, owl) = m.sam2_and_owlv2()?;
    Ok(owl.segment_text(owl_enc, sam2, sam2_enc, text)?.map(|p| SegMask::from_logits(SAM2_MASK_SIDE, &p.logits)))
}

/// For a coarse full-photo segmentation `coarse` and a zoomed `region = [rx0, ry0, rx1, ry1]`,
/// returns `(coarse_positive_fraction_in_region, optional_box_xyxy_in_region)` in `region`-local
/// `[0, 1]` coordinates.
fn coarse_in_region(coarse: &SegMask, region: [f64; 4]) -> Option<(f32, Option<[f32; 4]>)> {
    let side = coarse.side as usize;
    if side == 0 {
        return None;
    }
    let logits = coarse.logits()?;
    let bounds = coarse.bounds()?;
    let (bw, bh) = (bounds[2] - bounds[0], bounds[3] - bounds[1]);
    let (rw, rh) = (region[2] - region[0], region[3] - region[1]);
    if !(bw > 0.0 && bh > 0.0 && rw > 0.0 && rh > 0.0) {
        return None;
    }
    let cell_w = bw / side as f64;
    let cell_h = bh / side as f64;
    let mut total_in_region = 0usize;
    let mut pos_in_region = 0usize;
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for iy in 0..side {
        let cy0 = bounds[1] + iy as f64 * cell_h;
        let cy1 = cy0 + cell_h;
        let cy = 0.5 * (cy0 + cy1);
        if cy < region[1] || cy > region[3] {
            continue;
        }
        for ix in 0..side {
            let cx0 = bounds[0] + ix as f64 * cell_w;
            let cx1 = cx0 + cell_w;
            let cx = 0.5 * (cx0 + cx1);
            if cx < region[0] || cx > region[2] {
                continue;
            }
            total_in_region += 1;
            if logits.get(iy * side + ix).copied().unwrap_or(-16.0) > 0.0 {
                pos_in_region += 1;
                x0 = x0.min(cx0);
                y0 = y0.min(cy0);
                x1 = x1.max(cx1);
                y1 = y1.max(cy1);
            }
        }
    }
    if total_in_region == 0 {
        return None;
    }
    let frac = pos_in_region as f32 / total_in_region as f32;
    let bbox = if pos_in_region > 0 && x1 > x0 && y1 > y0 {
        let lx0 = ((x0 - region[0]) / rw).clamp(0.0, 1.0) as f32;
        let ly0 = ((y0 - region[1]) / rh).clamp(0.0, 1.0) as f32;
        let lx1 = ((x1 - region[0]) / rw).clamp(0.0, 1.0) as f32;
        let ly1 = ((y1 - region[1]) / rh).clamp(0.0, 1.0) as f32;
        (lx1 > lx0 && ly1 > ly0).then_some([lx0, ly0, lx1, ly1])
    } else {
        None
    };
    Some((frac, bbox))
}

/// Whether a zoomed detail pass catastrophically collapsed a non-trivial coarse object selection
/// (e.g. picking a single leaf inside a zoomed bush crop when no negative exclusion click asked
/// to shrink it, or dropping one of multiple clicked objects).
fn detail_collapsed(coarse_frac: Option<f32>, fine_logits: &[f32], pos_clicks: usize, has_neg_click: bool) -> bool {
    if has_neg_click || fine_logits.is_empty() {
        return false;
    }
    let Some(c_frac) = coarse_frac.filter(|&f| f >= 0.02) else {
        return false;
    };
    let fine_pos = fine_logits.iter().filter(|&&v| v > 0.0).count();
    let fine_frac = fine_pos as f32 / fine_logits.len() as f32;
    let min_ratio = if pos_clicks >= 2 { 0.55 } else { 0.35 };
    fine_frac < c_frac * min_ratio
}

fn ben2_mask(logits: Option<&[f32]>, invert: bool) -> Option<SegMask> {
    logits.map(|l| {
        if invert {
            let inv: Vec<f32> = l.iter().map(|v| -*v).collect();
            SegMask::from_logits(BEN2_MASK_SIDE, &inv)
        } else {
            SegMask::from_logits(BEN2_MASK_SIDE, l)
        }
    })
}

/// Resolves `Subject` (or inverted `Background`) using `BEN2` first, falling back to `EoMT` +
/// `SAM 2.1` salient foreground `thing` instances when `BEN2` returns `None` (including when `BEN2`
/// degenerates on a pure landscape) or misses `focus`.
fn open_subject_mask(
    m: &mut OpenMasks,
    cache: &mut LoadedEncoded,
    shared: &Shared,
    focus: Option<(f32, f32)>,
    invert: bool,
) -> Result<Option<SegMask>, Failure> {
    if let Some(logits) = ensure_ben2(m, cache, shared)? {
        let matches_focus = match focus {
            None => true,
            Some((fx, fy)) if (0.0..=1.0).contains(&fx) && (0.0..=1.0).contains(&fy) => {
                let ix = ((fx * BEN2_MASK_SIDE as f32).floor() as usize).min(BEN2_MASK_SIDE - 1);
                let iy = ((fy * BEN2_MASK_SIDE as f32).floor() as usize).min(BEN2_MASK_SIDE - 1);
                logits.get(iy * BEN2_MASK_SIDE + ix).copied().unwrap_or(-1.0) > 0.0
            }
            Some(_) => false,
        };
        if matches_focus {
            return Ok(ben2_mask(Some(logits), invert));
        }
    }
    ensure_sam2(m, cache, shared)?;
    ensure_eomt(m, cache, shared)?;
    let LoadedEncoded::Open { sam2: Some(sam2_enc), eomt: Some(eomt_enc), .. } = cache else {
        return Err("invalid cache".into());
    };
    let salient: Vec<_> = eomt_enc
        .instances()
        .iter()
        .filter(|inst| {
            let n = (inst.side * inst.side).max(1) as f32;
            let area = inst.mask.iter().filter(|&&v| v > 0).count() as f32 / n;
            if area >= 0.01 {
                return true;
            }
            if let Some((fx, fy)) = focus
                && (0.0..=1.0).contains(&fx)
                && (0.0..=1.0).contains(&fy)
            {
                let [x0, y0, x1, y1] = inst.box_xyxy;
                return fx >= x0 && fx <= x1 && fy >= y0 && fy <= y1;
            }
            false
        })
        .cloned()
        .collect();
    if salient.is_empty() {
        return Ok(None);
    }
    let sam2 = m.sam2()?;
    let opt = sam2.segment_subject(sam2_enc, focus, &salient)?;
    Ok(opt.map(|p| {
        if invert {
            let inv: Vec<f32> = p.logits.iter().map(|v| -*v).collect();
            SegMask::from_logits(SAM2_MASK_SIDE, &inv)
        } else {
            SegMask::from_logits(SAM2_MASK_SIDE, &p.logits)
        }
    }))
}

fn run_open_job(state: &mut State, shared: &Shared, job: &mut Job, dirs: &super::OpenDirs, failed: Option<&str>) -> Result<Option<SegMask>, Failure> {
    match std::mem::replace(&mut job.kind, Kind::Prepare) {
        Kind::Prepare => {
            let (m, cache) = open_cached(state, shared, job, dirs, failed)?;
            ensure_sam2(m, cache, shared)?;
            ensure_eomt(m, cache, shared)?;
            Ok(None)
        }
        Kind::Clicks(clicks) => {
            let (m, cache) = open_cached(state, shared, job, dirs, failed)?;
            ensure_sam2(m, cache, shared)?;
            ensure_eomt(m, cache, shared)?;
            let LoadedEncoded::Open { sam2: Some(sam2_enc), eomt: Some(eomt_enc), .. } = cache else {
                return Err("invalid cache".into());
            };
            let sam2 = m.sam2()?;
            let p = sam2.segment_clicks_guided(sam2_enc, &clicks, eomt_enc.instances())?;
            Ok(Some(SegMask::from_logits(SAM2_MASK_SIDE, &p.logits)))
        }
        Kind::Subject { focus } => {
            let (m, cache) = open_cached(state, shared, job, dirs, failed)?;
            open_subject_mask(m, cache, shared, focus, false)
        }
        Kind::Auto(auto) => {
            let (m, cache) = open_cached(state, shared, job, dirs, failed)?;
            match auto {
                super::AutoKind::Subject => open_subject_mask(m, cache, shared, None, false),
                super::AutoKind::Background => open_subject_mask(m, cache, shared, None, true),
                super::AutoKind::Sky => {
                    ensure_eomt(m, cache, shared)?;
                    let LoadedEncoded::Open { eomt: Some(eomt_enc), .. } = cache else {
                        return Err("invalid cache".into());
                    };
                    let eomt = m.eomt()?;
                    Ok(eomt.segment_labels(eomt_enc, &[119]).map(|p| SegMask::from_logits(EOMT_MASK_SIDE, &p.logits)))
                }
            }
        }
        Kind::Text(text) => {
            let (m, cache) = open_cached(state, shared, job, dirs, failed)?;
            match classify_prompt(&text) {
                PromptMatch::Subject => open_subject_mask(m, cache, shared, None, false),
                PromptMatch::Background => open_subject_mask(m, cache, shared, None, true),
                PromptMatch::Panoptic { labels, things_only: false } => {
                    ensure_eomt(m, cache, shared)?;
                    let LoadedEncoded::Open { eomt: Some(eomt_enc), .. } = cache else {
                        return Err("invalid cache".into());
                    };
                    let eomt = m.eomt()?;
                    if let Some(p) = eomt.segment_labels(eomt_enc, &labels) {
                        return Ok(Some(SegMask::from_logits(EOMT_MASK_SIDE, &p.logits)));
                    }
                    open_text_owlv2(m, cache, shared, &text)
                }
                PromptMatch::Panoptic { labels, things_only: true } => {
                    ensure_sam2(m, cache, shared)?;
                    ensure_eomt(m, cache, shared)?;
                    let LoadedEncoded::Open { sam2: Some(sam2_enc), eomt: Some(eomt_enc), .. } = cache else {
                        return Err("invalid cache".into());
                    };
                    let boxes = eomt_enc.boxes_for_labels(&labels);
                    if !boxes.is_empty() {
                        let (sam2, _) = m.sam2_and_eomt()?;
                        let mut combined = vec![-16.0f32; SAM2_MASK_SIDE * SAM2_MASK_SIDE];
                        for bx in boxes {
                            let p = sam2.segment_box(sam2_enc, bx, &[])?;
                            for (dst, src) in combined.iter_mut().zip(&p.logits) {
                                *dst = dst.max(*src);
                            }
                        }
                        if combined.iter().any(|&v| v > 0.0) {
                            return Ok(Some(SegMask::from_logits(SAM2_MASK_SIDE, &combined)));
                        }
                    }
                    if let Some(logits) = eomt_enc.logits_for_labels(&labels) {
                        return Ok(Some(SegMask::from_logits(EOMT_MASK_SIDE, &logits)));
                    }
                    open_text_owlv2(m, cache, shared, &text)
                }
                PromptMatch::OpenVocab => open_text_owlv2(m, cache, shared, &text),
            }
        }
        #[cfg(test)]
        #[allow(clippy::panic)]
        Kind::Panic => panic!("a test panic"),
        #[cfg(test)]
        #[allow(clippy::panic)]
        Kind::FailOnGpu { panic } => match failed.is_some() || job.cpu {
            false if panic => panic!("a test panic on the GPU"),
            false => Err(Failure::Model("a test error on the GPU".into())),
            true => Ok(None),
        },
        Kind::Detail { prompt, region, coarse } => {
            let input = render(job)?;
            let m = open_model(state, shared, dirs, job.cpu, failed)?;
            let (rw, rh) = (region[2] - region[0], region[3] - region[1]);
            if !(rw > 0.0 && rh > 0.0) {
                return Ok(None);
            }
            match prompt {
                Prompt::Clicks(clicks) => {
                    let inside: Vec<lightcraft_segment::Click> = clicks
                        .iter()
                        .map(|c| ((c.at.x - region[0]) / rw, (c.at.y - region[1]) / rh, c.include))
                        .filter(|(x, y, _)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))
                        .map(|(x, y, positive)| lightcraft_segment::Click { x: x as f32, y: y as f32, positive })
                        .collect();
                    let pos_count = inside.iter().filter(|c| c.positive).count();
                    if pos_count == 0 {
                        return Ok(None);
                    }
                    let has_neg = inside.iter().any(|c| !c.positive);
                    let prior = coarse.as_ref().and_then(|c| coarse_in_region(c, region));
                    let sam2 = m.sam2()?;
                    let enc = sam2.encode(&input.rgb, input.w, input.h)?;
                    let p = if pos_count == 1
                        && let Some((_, Some(bx))) = prior
                    {
                        sam2.segment_box(&enc, bx, &inside)?
                    } else {
                        sam2.segment_clicks_guided(&enc, &inside, &[])?
                    };
                    if detail_collapsed(prior.map(|(f, _)| f), &p.logits, pos_count, has_neg) {
                        return Ok(None);
                    }
                    Ok(Some(SegMask::from_logits_in(SAM2_MASK_SIDE, &p.logits, region)))
                }
                Prompt::Text(text) => {
                    if matches!(
                        classify_prompt(&text),
                        PromptMatch::Subject | PromptMatch::Background | PromptMatch::Panoptic { things_only: false, .. }
                    ) {
                        return Ok(None);
                    }
                    let (sam2, owl) = m.sam2_and_owlv2()?;
                    let sam2_enc = sam2.encode(&input.rgb, input.w, input.h)?;
                    let owl_enc = owl.encode(&input.rgb, input.w, input.h)?;
                    Ok(owl.segment_text(&owl_enc, sam2, &sam2_enc, &text)?.map(|p| SegMask::from_logits_in(SAM2_MASK_SIDE, &p.logits, region)))
                }
            }
        }
    }
}

fn run_job(state: &mut State, shared: &Shared, job: &mut Job, failed: Option<&str>) -> Result<Option<SegMask>, Failure> {
    if let Some(endpoint) = remote::configured() {
        let result = remote_job(state, shared, job, &endpoint);
        if result.is_err() {
            state.remote = None;
        }
        return result.map_err(|e| Failure::Other(format!("Remote SAM 3 failed: {e}. Check the worker and SSH tunnel, then retry.")));
    }
    if let Some(dirs) = job.open_dirs.clone()
        && (lightcraft_segment::is_open_dir(&dirs.sam2, &dirs.ben2, &dirs.eomt, &dirs.owlv2) || !lightcraft_segment::is_model_dir(&job.dir))
    {
        return run_open_job(state, shared, job, &dirs, failed);
    }
    let side = lightcraft_segment::MASK_SIDE;
    match std::mem::replace(&mut job.kind, Kind::Prepare) {
        Kind::Prepare => {
            encoded(state, shared, job, failed)?;
            Ok(None)
        }
        Kind::Clicks(clicks) => {
            let (m, enc) = encoded(state, shared, job, failed)?;
            let p = m.segment_clicks(enc, &clicks)?;
            Ok(Some(SegMask::from_logits(side, &p.logits)))
        }
        Kind::Text(text) => {
            let (m, enc) = encoded(state, shared, job, failed)?;
            let logits = text_logits(m, enc, &text)?;
            // the text heads may have moved to the CPU on the way (a failure on the GPU)
            shared.backend.lock().unwrap_or_else(PoisonError::into_inner).heads = Some(m.heads_device());
            Ok(logits.map(|l| SegMask::from_logits(side, &l)))
        }
        Kind::Auto(auto) => {
            let (m, enc) = encoded(state, shared, job, failed)?;
            match auto {
                super::AutoKind::Subject => {
                    let subject = m.segment_subject(enc, None, 0.5)?;
                    shared.backend.lock().unwrap_or_else(PoisonError::into_inner).heads = Some(m.heads_device());
                    Ok(subject.map(|p| SegMask::from_logits(side, &p.logits)))
                }
                super::AutoKind::Background => {
                    let subject = m.segment_subject(enc, None, 0.5)?;
                    shared.backend.lock().unwrap_or_else(PoisonError::into_inner).heads = Some(m.heads_device());
                    Ok(subject.map(|p| {
                        let inv: Vec<f32> = p.logits.iter().map(|v| -*v).collect();
                        SegMask::from_logits(side, &inv)
                    }))
                }
                super::AutoKind::Sky => {
                    let logits = text_logits(m, enc, "sky")?;
                    shared.backend.lock().unwrap_or_else(PoisonError::into_inner).heads = Some(m.heads_device());
                    Ok(logits.map(|l| SegMask::from_logits(side, &l)))
                }
            }
        }
        Kind::Subject { focus } => {
            let (m, enc) = encoded(state, shared, job, failed)?;
            // (the reference score threshold, as Describe uses)
            let subject = m.segment_subject(enc, focus, 0.5)?;
            // the text heads may have moved to the CPU on the way (a failure on the GPU), as for Describe
            shared.backend.lock().unwrap_or_else(PoisonError::into_inner).heads = Some(m.heads_device());
            Ok(subject.map(|p| SegMask::from_logits(side, &p.logits)))
        }
        #[cfg(test)]
        #[allow(clippy::panic)]
        Kind::Panic => panic!("a test panic"),
        #[cfg(test)]
        #[allow(clippy::panic)]
        Kind::FailOnGpu { panic } => match failed.is_some() || job.cpu {
            false if panic => panic!("a test panic on the GPU"),
            false => Err(Failure::Model("a test error on the GPU".into())),
            true => Ok(None),
        },
        Kind::Detail { prompt, region, .. } => {
            let input = render(job)?;
            let m = model(state, shared, &job.dir, job.cpu, failed)?;
            let t = web_time::Instant::now();
            let enc = m.encode(&input.rgb, input.w, input.h);
            note_detail(shared, m);
            let mut enc = enc?;
            let (rw, rh) = (region[2] - region[0], region[3] - region[1]);
            if !(rw > 0.0 && rh > 0.0) {
                return Ok(None);
            }
            let logits = match prompt {
                Prompt::Clicks(clicks) => {
                    let inside: Vec<lightcraft_segment::Click> = clicks
                        .iter()
                        .map(|c| ((c.at.x - region[0]) / rw, (c.at.y - region[1]) / rh, c.include))
                        .filter(|(x, y, _)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))
                        .map(|(x, y, positive)| lightcraft_segment::Click { x: x as f32, y: y as f32, positive })
                        .collect();
                    if !inside.iter().any(|c| c.positive) {
                        return Ok(None);
                    }
                    Some(m.segment_clicks(&mut enc, &inside)?.logits)
                }
                Prompt::Text(text) => text_logits(m, &mut enc, &text)?,
            };
            log::info!("SAM 3 detail pass ({}×{}) in {:?}", input.w, input.h, t.elapsed());
            Ok(logits.map(|l| SegMask::from_logits_in(side, &l, region)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(tag: Tag, reply: &mpsc::Sender<Outcome>) -> Job {
        // an empty folder: loading fails with an error (no model files)
        let dir = std::env::temp_dir().join(format!("lc-sam3-worker-none-{}", std::process::id()));
        Job { dir, open_dirs: None, cpu: false, key: 1, render: None, missing: None, kind: Kind::Prepare, tag, reply: reply.clone() }
    }

    #[test]
    fn errors_come_back_and_the_counters_return_to_zero() {
        let mut w = Worker::default();
        let (tx, rx) = mpsc::channel();
        for _ in 0..3 {
            w.submit(job(Tag::Wait, &tx)).unwrap();
        }
        for _ in 0..3 {
            let o = rx.recv_timeout(Duration::from_secs(30)).unwrap();
            assert!(o.result.unwrap_err().contains("not found"));
        }
        let t = web_time::Instant::now();
        while w.pending() > 0 && t.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        assert_eq!(w.pending(), 0);
        assert!(!w.encoding() && !w.loaded());
    }

    #[test]
    fn a_panic_in_a_job_is_an_error_and_the_worker_carries_on() {
        let shared = Shared::default();
        let (tx, rx) = mpsc::channel();
        let (jtx, jrx) = mpsc::channel();
        let mut j = job(Tag::Wait, &tx);
        j.kind = Kind::Panic;
        jtx.send(j).unwrap();
        jtx.send(job(Tag::Wait, &tx)).unwrap();
        shared.pending.store(2, Ordering::SeqCst);
        drop(jtx);
        run(&jrx, &shared, Duration::from_secs(60), false);
        let first = rx.recv().unwrap();
        assert!(first.result.unwrap_err().contains("failed unexpectedly"));
        let second = rx.recv().unwrap();
        assert!(second.result.is_err(), "the next job still runs");
        assert_eq!(shared.pending.load(Ordering::SeqCst), 0, "counters reset");
        assert!(!shared.encoding.load(Ordering::SeqCst));
    }

    #[test]
    fn a_newer_request_for_the_same_selection_supersedes_a_queued_one() {
        let (tx, rx) = mpsc::channel();
        let (jtx, jrx) = mpsc::channel();
        let clicks = |n: usize| Tag::Clicks {
            photo: lightcraft_catalog::PhotoId(1),
            mask: 1,
            comp: 0,
            hint: vec![lightcraft_geom::Point::new(0.5, 0.5); n],
            exclude: vec![],
        };
        for n in 1..=3 {
            jtx.send(job(clicks(n), &tx)).unwrap();
        }
        drop(jtx);
        let shared = Shared::default();
        shared.pending.store(3, Ordering::SeqCst);
        run(&jrx, &shared, Duration::from_secs(60), false);
        let out: Vec<Outcome> = rx.try_iter().collect();
        assert_eq!(out.len(), 3);
        assert!(out[0].superseded && out[1].superseded && !out[2].superseded);
        assert_eq!(shared.pending.load(Ordering::SeqCst), 0);
    }

    /// A model folder whose checkpoint holds no tensors: it loads with an accelerator, never in candle.
    #[allow(clippy::unwrap_used)]
    fn empty_model(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lc-sam3-worker-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = 2u64.to_le_bytes().to_vec();
        st.extend_from_slice(b"{}");
        std::fs::write(dir.join(lightcraft_segment::WEIGHTS_FILE), st).unwrap();
        std::fs::write(dir.join("vocab.json"), "{}").unwrap();
        std::fs::write(dir.join("merges.txt"), "").unwrap();
        dir
    }

    /// A GPU backbone that answers with zeros, or fails on every photo.
    struct FakeGpu(bool);

    impl BackboneAccel for FakeGpu {
        fn forward(&self, _: &[f32]) -> Result<Vec<f32>, String> {
            if self.0 { Err("device lost".into()) } else { Ok(vec![0.0; 1024 * 72 * 72]) }
        }
        fn device(&self) -> String {
            "Fake GPU (Vulkan)".into()
        }
    }

    fn fake_gpu(_: &WeightReader) -> Result<Box<dyn BackboneAccel>, String> {
        Ok(Box::new(FakeGpu(false)))
    }

    fn failing_gpu(_: &WeightReader) -> Result<Box<dyn BackboneAccel>, String> {
        Ok(Box::new(FakeGpu(true)))
    }

    fn no_gpu(_: &WeightReader) -> Result<Box<dyn BackboneAccel>, String> {
        Err("no GPU adapter".into())
    }

    #[allow(clippy::panic)]
    fn never(_: &WeightReader) -> Result<Box<dyn BackboneAccel>, String> {
        panic!("the GPU backbone was built")
    }

    #[allow(clippy::unwrap_used)]
    fn backend(shared: &Shared) -> Backend {
        shared.backend.lock().unwrap().clone()
    }

    #[test]
    fn the_backbone_goes_to_the_gpu_only_where_candle_has_none_and_the_gpu_is_on() {
        // macOS: candle runs everything on Metal, as before (the GPU switches are wgpu's)
        assert_eq!(placement(false, None, false), Placement::Best);
        assert_eq!(placement(false, Some("disabled by LIGHTCRAFT_GPU=0".into()), false), Placement::Best);
        // elsewhere: the backbone on the GPU unless it is switched off
        assert_eq!(placement(true, None, false), Placement::GpuBackbone);
        let off = "disabled by the GPU rendering preference (app.gpu)";
        assert_eq!(placement(true, Some(off.into()), false), Placement::Cpu(off.into()));
    }

    #[test]
    fn the_cpu_chosen_in_settings_wins_on_every_platform() {
        let chosen = Placement::Cpu(super::super::CPU_CHOSEN.into());
        // macOS (Metal) and elsewhere, the GPU on or off
        for best_is_cpu in [false, true] {
            for off in [None, Some("disabled by LIGHTCRAFT_GPU=0".to_string())] {
                assert_eq!(placement(best_is_cpu, off.clone(), true), chosen, "{best_is_cpu} {off:?}");
            }
        }
        assert_eq!(super::super::CPU_CHOSEN, "the CPU is chosen in Settings (AI masks)");
    }

    #[test]
    fn switching_the_gpu_or_the_choice_reloads_only_a_model_it_moves() {
        let cpu = |why: &str| Placement::Cpu(why.into());
        let chosen = || placement(true, None, true);
        // the GPU switch: Metal stays; the wgpu backbone goes to the CPU and back
        assert!(!moves(&Placement::Best, &placement(false, Some("off".into()), false), false));
        assert!(moves(&Placement::GpuBackbone, &placement(true, Some("off".into()), false), true));
        assert!(moves(&cpu("off"), &placement(true, None, false), true));
        // without a GPU backbone candle's best device is the CPU: the GPU switch moves nothing
        assert!(!moves(&Placement::Best, &cpu("off"), true));
        assert!(!moves(&cpu("off"), &Placement::Best, true));
        // the choice: Metal (macOS) or the GPU backbone to the CPU and back
        assert!(moves(&Placement::Best, &placement(false, None, true), false));
        assert!(moves(&placement(false, None, true), &placement(false, None, false), false));
        assert!(moves(&Placement::GpuBackbone, &chosen(), true));
        // the CPU for one reason or the other: it stays loaded
        assert!(!moves(&cpu("disabled by LIGHTCRAFT_GPU=0"), &chosen(), true));
        assert!(!moves(&chosen(), &cpu("disabled by LIGHTCRAFT_GPU=0"), false));
        assert!(!moves(&Placement::GpuBackbone, &placement(true, None, false), true));
    }

    #[test]
    fn with_the_cpu_chosen_the_gpu_backbone_is_never_built() {
        let dir = empty_model("chosen");
        // candle loads on the CPU (and fails: the checkpoint is empty), without touching the GPU
        assert!(load(&dir, Device::Cpu, &placement(true, None, true), never).is_err());
        assert!(load(&dir, Device::Cpu, &placement(false, None, true), never).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_gpu_backbone_loads_and_reports_where_it_runs() {
        let dir = empty_model("gpu");
        let m = load(&dir, Device::Cpu, &Placement::GpuBackbone, fake_gpu).unwrap();
        let shared = Shared::default();
        note_loaded(&shared, &m, &Placement::GpuBackbone);
        let b = backend(&shared);
        assert_eq!(
            (b.device.as_deref(), b.runtime.as_deref(), b.heads.as_deref(), b.fallback.as_deref()),
            (Some("Fake GPU (Vulkan)"), Some("wgpu"), Some("CPU"), None)
        );
        let enc = m.encode(&[0; 8 * 8 * 3], 8, 8);
        note_run(&shared, &m, enc.is_ok().then_some(Duration::from_millis(812)));
        assert_eq!(backend(&shared).encode_ms, Some(812));
        let json = serde_json::to_value(backend(&shared)).unwrap();
        assert_eq!(json["device"], "Fake GPU (Vulkan)");
        assert_eq!(json["encodeMs"], 812);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn with_the_gpu_switched_off_the_gpu_backbone_is_never_built() {
        let dir = empty_model("off");
        let off = Placement::Cpu("disabled by LIGHTCRAFT_GPU_BACKEND=off".into());
        // candle loads (and fails: the checkpoint is empty), without touching the GPU
        assert!(load(&dir, Device::Cpu, &off, never).is_err());
        assert!(load(&dir, Device::Cpu, &Placement::Best, never).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_gpu_that_cannot_be_used_leaves_the_backbone_to_the_cpu() {
        let dir = empty_model("nogpu");
        // without an adapter candle loads the backbone (failing here only for the empty checkpoint)
        let e = load(&dir, Device::Cpu, &Placement::GpuBackbone, no_gpu).err().unwrap();
        assert!(!e.to_string().contains("no GPU adapter"), "{e}");
        // a GPU that fails on a photo: the CPU takes over, and the status says why
        let m = load(&dir, Device::Cpu, &Placement::GpuBackbone, failing_gpu).unwrap();
        let shared = Shared::default();
        note_loaded(&shared, &m, &Placement::GpuBackbone);
        assert_eq!(backend(&shared).runtime.as_deref(), Some("wgpu"));
        let enc = m.encode(&[0; 8 * 8 * 3], 8, 8);
        note_run(&shared, &m, enc.is_ok().then_some(Duration::from_millis(1)));
        let b = backend(&shared);
        assert_eq!((b.device.as_deref(), b.runtime.as_deref()), (Some("CPU"), Some("candle")));
        assert!(b.fallback.as_deref().is_some_and(|f| f.contains("device lost")), "{b:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_environment_switches_and_a_failed_gpu_keep_the_model_on_the_cpu_also_on_macos() {
        // candle's GPU failed this session: the CPU, with the reason, wherever candle has a GPU or not
        for best_is_cpu in [false, true] {
            assert_eq!(wanted(best_is_cpu, false, Some("the GPU couldn't run it")), Placement::Cpu("the GPU couldn't run it".into()));
        }
        // the CPU chosen in Settings still says so
        assert_eq!(wanted(false, true, Some("x")), Placement::Cpu(super::super::CPU_CHOSEN.into()));
        // otherwise as `placement`, with the environment switches deciding for Metal too
        let want = match lightcraft_gpu::env_off_reason() {
            Some(why) => Placement::Cpu(why.into()),
            None => Placement::Best,
        };
        assert_eq!(wanted(false, false, None), want);
    }

    /// Run `kinds` in turn on a worker where candle has a GPU (`metal`) or not, the CPU chosen or not; their outcomes.
    fn run_kinds(metal: bool, cpu: bool, kinds: Vec<Kind>) -> Vec<Outcome> {
        let (tx, rx) = mpsc::channel();
        let (jtx, jrx) = mpsc::channel();
        let shared = Shared::default();
        shared.pending.store(kinds.len(), Ordering::SeqCst);
        for kind in kinds {
            let mut j = job(Tag::Wait, &tx);
            j.kind = kind;
            j.cpu = cpu;
            jtx.send(j).unwrap();
        }
        drop(jtx);
        run(&jrx, &shared, Duration::from_secs(60), metal);
        assert_eq!(shared.pending.load(Ordering::SeqCst), 0, "counters reset");
        assert!(!shared.encoding.load(Ordering::SeqCst));
        rx.try_iter().collect()
    }

    /// The tests of the CPU fallback assume the GPU isn't switched off in the environment (it never is tried then).
    fn gpu_allowed() -> bool {
        let ok = lightcraft_gpu::env_off_reason().is_none();
        if !ok {
            lightcraft_testkit::skip!(Gpu, "the GPU is switched off in the environment");
        }
        ok
    }

    #[test]
    fn a_job_that_panics_on_the_gpu_runs_on_the_cpu_and_so_do_the_next_ones() {
        if !gpu_allowed() {
            return;
        }
        // issue #1974: candle panics compiling a Metal kernel the GPU's compiler can't build
        let out = run_kinds(true, false, vec![Kind::FailOnGpu { panic: true }, Kind::FailOnGpu { panic: true }]);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0].result, Ok(None)), "retried on the CPU: {:?}", out[0].result.as_ref().err());
        assert_eq!(out[0].notice.as_deref(), Some(GPU_FAILED));
        assert!(matches!(out[1].result, Ok(None)), "the next job starts on the CPU");
        assert_eq!(out[1].notice, None, "said once");
    }

    #[test]
    fn a_model_error_on_the_gpu_is_retried_on_the_cpu_too() {
        if !gpu_allowed() {
            return;
        }
        let out = run_kinds(true, false, vec![Kind::FailOnGpu { panic: false }]);
        assert!(matches!(out[0].result, Ok(None)));
        assert_eq!(out[0].notice.as_deref(), Some(GPU_FAILED));
    }

    #[test]
    fn a_job_that_fails_on_the_cpu_too_keeps_the_gpu() {
        if !gpu_allowed() {
            return;
        }
        let out = run_kinds(true, false, vec![Kind::Panic, Kind::FailOnGpu { panic: true }]);
        assert!(out[0].result.as_ref().unwrap_err().contains("failed unexpectedly"), "reported as before");
        assert_eq!(out[0].notice, None);
        // the next job still starts on the GPU, fails there and works on the CPU
        assert!(matches!(out[1].result, Ok(None)));
        assert_eq!(out[1].notice.as_deref(), Some(GPU_FAILED));
    }

    #[test]
    fn missing_model_files_are_not_retried_on_the_cpu() {
        let out = run_kinds(true, false, vec![Kind::Prepare]);
        assert!(out[0].result.as_ref().unwrap_err().contains("not found"));
        assert_eq!(out[0].notice, None);
    }

    #[test]
    fn a_worker_on_the_cpu_never_tries_the_gpu() {
        // the CPU chosen in Settings, and a build where candle has no GPU
        for (metal, cpu) in [(true, true), (false, true)] {
            let out = run_kinds(metal, cpu, vec![Kind::FailOnGpu { panic: true }]);
            assert!(matches!(out[0].result, Ok(None)));
            assert_eq!(out[0].notice, None);
        }
        // no GPU path (not macOS): a failure is reported, not retried
        let out = run_kinds(false, false, vec![Kind::FailOnGpu { panic: false }]);
        assert!(out[0].result.is_err());
        assert_eq!(out[0].notice, None);
    }

    #[test]
    fn a_cpu_model_kept_for_another_reason_shows_that_reason() {
        let dir = empty_model("reason");
        let shared = Shared::default();
        let mut state = State::default();
        let chosen = Placement::Cpu(super::super::CPU_CHOSEN.into());
        // loaded with the CPU chosen (put there by hand: the empty checkpoint doesn't load)
        state.placement = Some((chosen.clone(), true));
        shared.backend.lock().unwrap().fallback = Some(super::super::CPU_CHOSEN.into());
        // the choice goes back to Automatic while the CPU stays for another reason: the new reason shows (the reload
        // that follows here is only because no model was in memory)
        let why = "the GPU couldn't run it";
        let _ = model(&mut state, &shared, &dir, false, Some(why));
        assert_eq!(backend(&shared).fallback.as_deref(), Some(why));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_detail_pass_leaves_the_last_photos_times_alone() {
        let dir = empty_model("detail");
        let m = load(&dir, Device::Cpu, &Placement::GpuBackbone, failing_gpu).unwrap();
        let shared = Shared::default();
        note_loaded(&shared, &m, &Placement::GpuBackbone);
        {
            let mut b = shared.backend.lock().unwrap();
            (b.encode_ms, b.analyze_ms) = (Some(812), Some(900));
        }
        // the zoomed-in region: the GPU fails on it, and the status says where the backbone runs now
        let _ = m.encode(&[0; 8 * 8 * 3], 8, 8);
        note_detail(&shared, &m);
        let b = backend(&shared);
        assert_eq!((b.device.as_deref(), b.runtime.as_deref()), (Some("CPU"), Some("candle")));
        assert!(b.fallback.as_deref().is_some_and(|f| f.contains("device lost")), "{b:?}");
        assert_eq!((b.encode_ms, b.analyze_ms), (Some(812), Some(900)), "the last photo's times");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn coarse_box_in_region_and_detail_collapse_guard_protect_whole_object_selections() {
        // Coarse bush covers [0.60..0.67, 0.58..0.64] on a 64x64 grid; zoomed region is [0.58, 0.53, 0.70, 0.69].
        let side = 64usize;
        let mut logits = vec![-8.0f32; side * side];
        for y in 0..side {
            let ny = (y as f64 + 0.5) / side as f64;
            for x in 0..side {
                let nx = (x as f64 + 0.5) / side as f64;
                if (0.60..=0.67).contains(&nx) && (0.58..=0.64).contains(&ny) {
                    logits[y * side + x] = 6.0;
                }
            }
        }
        let coarse = SegMask::from_logits(side, &logits);
        let region = [0.58, 0.53, 0.70, 0.69];
        let (frac, bbox) = coarse_in_region(&coarse, region).expect("coarse in region");
        let bx = bbox.expect("bounding box inside region");
        assert!(frac > 0.15 && frac < 0.35, "expected ~22% coverage in region, got {frac}");
        assert!(bx[0] > 0.10 && bx[2] < 0.85 && bx[1] > 0.25 && bx[3] < 0.75, "mapped box: {bx:?}");

        // Single-leaf collapse (~1.5% of region) without negative clicks is rejected.
        let mut collapsed = vec![-8.0f32; 64 * 64];
        for y in 30..38 {
            for x in 30..38 {
                collapsed[y * 64 + x] = 6.0;
            }
        }
        assert!(detail_collapsed(Some(frac), &collapsed, 1, false));
        // With a negative exclusion click, shrinking is intentional and allowed.
        assert!(!detail_collapsed(Some(frac), &collapsed, 1, true));

        // Genuine edge refinement preserving the bush (~20% of region) is accepted.
        let mut refined = vec![-8.0f32; 64 * 64];
        for y in 20..44 {
            for x in 12..46 {
                refined[y * 64 + x] = 6.0;
            }
        }
        assert!(!detail_collapsed(Some(frac), &refined, 1, false));
    }
}
