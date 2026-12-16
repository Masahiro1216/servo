/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Virtual time and idle reporting for a single page per process.
//!
//! Everything here is off unless an embedder calls [`enable_monitoring`] (idle and problem
//! reporting) or [`enable_virtual_time`] (a page clock that only moves when the embedder
//! advances it). Both are process-wide: they assume one page per process, which is how
//! `servo-cli` runs.
//!
//! The virtual clock only applies on threads that called [`mark_page_thread`] (the
//! window event loops). Workers, the network stack, and the renderer keep reading real
//! time. So do cookie expiry and TLS certificate checks.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::Sender;

static MONITORING: AtomicBool = AtomicBool::new(false);
static VIRTUAL: AtomicBool = AtomicBool::new(false);

/// Page clock reads (`Date.now()`, `performance.now()`) while the clock is stopped
/// after which the clock moves by [`READ_ADVANCE`], so that a loop that spins until
/// the clock moves still ends.
pub const READS_PER_ADVANCE: u64 = 10_000;
pub const READ_ADVANCE: Duration = Duration::from_millis(1);
/// Tasks run while the clock is stopped after which the clock moves by
/// [`TASK_ADVANCE`], so that endless task chains that never wait on a timer
/// (`MessageChannel` ping-pong, for example) still let time pass.
pub const TASKS_PER_ADVANCE: u64 = 1_000;
pub const TASK_ADVANCE: Duration = Duration::from_millis(4);

struct Origin {
    instant: Instant,
    cross_process_nanos: u64,
    wall_micros: f64,
}

static ORIGIN: OnceLock<Origin> = OnceLock::new();
static ELAPSED_NANOS: AtomicU64 = AtomicU64::new(0);
static READS: AtomicU64 = AtomicU64::new(0);
static TASKS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static PAGE_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Turn on idle and problem reporting. Call before the first page is created.
pub fn enable_monitoring() {
    MONITORING.store(true, Ordering::SeqCst);
}

pub fn monitoring() -> bool {
    MONITORING.load(Ordering::Relaxed)
}

/// Turn on the virtual page clock (implies monitoring). Call before the first page is
/// created. The clock starts at the current real time and then only moves forward when
/// [`advance_to`] is called, or when the page keeps running without waiting (see
/// [`READS_PER_ADVANCE`] and [`TASKS_PER_ADVANCE`]).
pub fn enable_virtual_time() {
    let cross_process_nanos_now = crate::cross_process_instant::CrossProcessInstant::real_now().raw_nanos();
    enable_monitoring();
    let wall_micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as f64;
    let _ = ORIGIN.set(Origin {
        instant: Instant::now(),
        cross_process_nanos: cross_process_nanos_now,
        wall_micros,
    });
    VIRTUAL.store(true, Ordering::SeqCst);
}

pub fn virtual_time_enabled() -> bool {
    VIRTUAL.load(Ordering::Relaxed)
}

/// Mark the current thread as one that runs page script, so it reads the page clock.
pub fn mark_page_thread() {
    PAGE_THREAD.with(|flag| flag.set(true));
}

/// Whether clock reads on this thread should see the page clock.
pub fn applies_here() -> bool {
    virtual_time_enabled() && PAGE_THREAD.with(|flag| flag.get())
}

/// How far the page clock has moved since it was enabled.
pub fn elapsed() -> Duration {
    Duration::from_nanos(ELAPSED_NANOS.load(Ordering::SeqCst))
}

fn origin() -> &'static Origin {
    ORIGIN.get().expect("virtual time is not enabled")
}

/// The page clock as an [`Instant`]. Only meaningful when virtual time is enabled.
pub fn virtual_instant() -> Instant {
    origin().instant + elapsed()
}

/// Time since the page clock was enabled, for an [`Instant`] on that clock.
pub fn since_origin(instant: Instant) -> Duration {
    instant.saturating_duration_since(origin().instant)
}

/// The page clock in the units of `CrossProcessInstant`.
pub fn virtual_cross_process_nanos() -> u64 {
    origin().cross_process_nanos + ELAPSED_NANOS.load(Ordering::SeqCst)
}

/// The page clock as microseconds since the Unix epoch, for `Date`.
pub fn virtual_wall_micros() -> f64 {
    origin().wall_micros + (ELAPSED_NANOS.load(Ordering::SeqCst) / 1000) as f64
}

/// `Instant::now()`, or the page clock on page threads when virtual time is on.
pub fn now_instant() -> Instant {
    if applies_here() {
        virtual_instant()
    } else {
        Instant::now()
    }
}

/// Move the page clock forward to `target` (time since it was enabled). Never moves it
/// back. Wakes every page thread so that timers which are now due run.
pub fn advance_to(target: Duration) {
    let target = target.as_nanos() as u64;
    let previous = ELAPSED_NANOS.fetch_max(target, Ordering::SeqCst);
    if target > previous {
        READS.store(0, Ordering::SeqCst);
        TASKS.store(0, Ordering::SeqCst);
        wake_page_threads();
    }
}

fn force_advance(by: Duration, reason: &str) {
    let mut report = REPORT.lock().unwrap();
    report.forced_advances += 1;
    if report.forced_advances == 1 {
        report.notes.push(format!(
            "forced-advance: {reason}; the clock moved without the page waiting"
        ));
    }
    drop(report);
    advance_to(elapsed() + by);
}

/// Called for every page-visible clock read. Moves the clock after many reads with no
/// other progress, so `while (performance.now() - t < 300) {}` ends.
pub fn note_page_clock_read() {
    if !applies_here() {
        return;
    }
    if READS.fetch_add(1, Ordering::SeqCst) + 1 >= READS_PER_ADVANCE {
        force_advance(READ_ADVANCE, "the page spun on the clock");
    }
}

/// Called for every task a page thread runs. Moves the clock after many tasks with no
/// other progress, so endless task chains still let time pass.
pub fn note_task_run() {
    if !applies_here() {
        return;
    }
    if TASKS.fetch_add(1, Ordering::SeqCst) + 1 >= TASKS_PER_ADVANCE {
        force_advance(TASK_ADVANCE, "the page kept queueing tasks");
    }
}

// ---------------------------------------------------------------------------------------
// Page threads: their state at the moment they go to sleep.

/// What one page thread reported right before it blocked waiting for its next message.
#[derive(Clone, Debug, Default)]
pub struct ThreadState {
    /// Bumped every time the thread wakes up and every time it goes to sleep.
    pub generation: u64,
    /// The thread is blocked in its event loop with nothing due to run.
    pub idle: bool,
    /// Time (on the page clock, since it was enabled) of the next timer, if any.
    /// This includes the thread's own "update the rendering" ticks.
    pub next_timer: Option<Duration>,
    /// Number of timers waiting.
    pub timers: usize,
    /// The page has `requestAnimationFrame` callbacks or running CSS animations.
    pub animation_frames: bool,
    /// When the earliest one-shot timer (one a reader would wait for, unlike
    /// `setInterval` or a chain of timeouts) is due, on the page clock: the virtual
    /// clock when virtual time is on, real time otherwise.
    pub next_one_shot: Option<Instant>,
}

struct PageThread {
    state: Mutex<ThreadState>,
    wake: Sender<()>,
    /// Whether anything is waiting in the thread's incoming queues.
    has_queued: Box<dyn Fn() -> bool + Send + Sync>,
}

static THREADS: LazyLock<Mutex<Vec<Arc<PageThread>>>> = LazyLock::new(Default::default);

thread_local! {
    static THIS_THREAD: std::cell::RefCell<Option<Arc<PageThread>>> = const { std::cell::RefCell::new(None) };
}

/// Register the current page thread. `wake` is a channel the thread's event loop
/// selects on; `has_queued` checks its incoming queues without taking anything.
pub fn register_page_thread(wake: Sender<()>, has_queued: Box<dyn Fn() -> bool + Send + Sync>) {
    mark_page_thread();
    let thread = Arc::new(PageThread {
        state: Mutex::new(ThreadState::default()),
        wake,
        has_queued,
    });
    THREADS.lock().unwrap().push(thread.clone());
    THIS_THREAD.with(|this| *this.borrow_mut() = Some(thread));
}

/// The current page thread has a message ready and is about to take it out of its
/// queue. Must be called before taking it (see [`snapshot`]).
pub fn thread_woke() {
    THIS_THREAD.with(|this| {
        if let Some(thread) = &*this.borrow() {
            let mut state = thread.state.lock().unwrap();
            state.generation += 1;
            state.idle = false;
        }
    });
}

/// The current page thread is about to block. `idle` is false when it already knows it
/// has more to do.
pub fn thread_sleeping(mut new_state: ThreadState) {
    THIS_THREAD.with(|this| {
        if let Some(thread) = &*this.borrow() {
            let mut state = thread.state.lock().unwrap();
            new_state.generation = state.generation + 1;
            *state = new_state;
        }
    });
}

fn wake_page_threads() {
    for thread in THREADS.lock().unwrap().iter() {
        let _ = thread.wake.send(());
    }
}

/// The current page thread is exiting.
pub fn unregister_page_thread() {
    THIS_THREAD.with(|this| {
        if let Some(thread) = this.borrow_mut().take() {
            THREADS
                .lock()
                .unwrap()
                .retain(|other| !Arc::ptr_eq(other, &thread));
        }
    });
}

fn live_threads() -> Vec<Arc<PageThread>> {
    THREADS.lock().unwrap().clone()
}

// ---------------------------------------------------------------------------------------
// Work the page is waiting for, and things that went wrong.

#[derive(Clone, Debug)]
pub struct PendingRequest {
    pub url: String,
    pub started: Instant,
    /// A connection that stays open on purpose (`EventSource`): never waited for.
    pub stream: bool,
    /// Fetched for a `<script>`: failures are reported as `script-failed` instead.
    pub script: bool,
    /// Why it failed, once known (an HTTP error status arrives before the body ends).
    pub failure: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub requests: BTreeMap<String, PendingRequest>,
    /// Requests started per URL, to stop runaway polling.
    pub requests_per_url: HashMap<String, u32>,
    /// IndexedDB requests and transactions not finished yet.
    pub async_operations: i64,
    pub async_operations_changed: Option<Instant>,
    pub problems: Vec<(String, String)>,
    pub uses: Vec<String>,
    pub notes: Vec<String>,
    pub forced_advances: u64,
}

static REPORT: LazyLock<Mutex<Report>> = LazyLock::new(Default::default);

pub fn request_started(id: String, url: String, script: bool) {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    *report.requests_per_url.entry(url.clone()).or_default() += 1;
    report.requests.insert(
        id,
        PendingRequest {
            url,
            started: Instant::now(),
            stream: false,
            script,
            failure: None,
        },
    );
}

pub fn request_is_stream(id: &str) {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    if let Some(request) = report.requests.get_mut(id) {
        request.stream = true;
    }
    drop(report);
    note_use("sse");
}

/// The request failed (network error or HTTP error status); it may still be running.
pub fn request_failed(id: &str, reason: String) {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    if let Some(request) = report.requests.get_mut(id) {
        request.failure.get_or_insert(reason);
    }
}

/// The request finished and its last answer has been handled by the page.
pub fn request_finished(id: &str) {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    let Some(request) = report.requests.remove(id) else {
        return;
    };
    if let Some(reason) = request.failure {
        if !request.script {
            report
                .problems
                .push(("request-failed".into(), format!("{} ({reason})", request.url)));
        }
    }
}

/// The request was cancelled by the page or by navigation: no longer waited for.
pub fn request_cancelled(id: &str) {
    if !monitoring() {
        return;
    }
    REPORT.lock().unwrap().requests.remove(id);
}

pub fn async_operation_started() {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    report.async_operations += 1;
    report.async_operations_changed = Some(Instant::now());
}

pub fn async_operation_finished() {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    report.async_operations -= 1;
    report.async_operations_changed = Some(Instant::now());
}

/// `kind` is one of `request-failed`, `script-failed`, `exception`.
pub fn note_problem(kind: &str, detail: String) {
    if !monitoring() {
        return;
    }
    REPORT
        .lock()
        .unwrap()
        .problems
        .push((kind.to_owned(), detail));
}

/// `what` is one of `worker`, `sse`, `websocket`.
pub fn note_use(what: &str) {
    if !monitoring() {
        return;
    }
    let mut report = REPORT.lock().unwrap();
    if !report.uses.iter().any(|used| used == what) {
        report.uses.push(what.to_owned());
    }
}

pub fn note(text: String) {
    if !monitoring() {
        return;
    }
    REPORT.lock().unwrap().notes.push(text);
}

pub fn report() -> Report {
    REPORT.lock().unwrap().clone()
}

// ---------------------------------------------------------------------------------------
// The embedder's view.

/// A consistent snapshot of every page thread.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Every page thread is blocked with nothing due, nothing is waiting in any of
    /// their queues, and none of them changed state while this was checked.
    pub quiet: bool,
    pub threads: Vec<ThreadState>,
    pub next_timer: Option<Duration>,
    pub timers: usize,
    pub animation_frames: bool,
    /// The earliest one-shot timer of any page thread (see [`ThreadState::next_one_shot`]).
    pub next_one_shot: Option<Instant>,
    /// Sum of the threads' generations. Every wake-up and every sleep adds one, so
    /// if it is the same in two snapshots (with the same threads), no page thread
    /// ran in between.
    pub generation: u64,
}

/// A [`Snapshot`] and a [`Report`] taken together: the requests are read while every
/// page thread's state is held still, so the two agree.
#[derive(Clone, Debug, Default)]
pub struct Observation {
    pub snapshot: Snapshot,
    pub report: Report,
}

/// Check whether all page threads are idle.
///
/// A message can be on its way from one thread to another. To avoid calling that
/// "idle", this holds every page thread's state lock while it reads the states and
/// checks every queue. A page thread only takes a message out of a queue after it has
/// marked itself busy, which needs that lock (see [`thread_woke`]): so during the
/// check, a message that has arrived is either still in a queue, or its thread is
/// already marked busy. Work done on other threads on the page's behalf (network,
/// IndexedDB) is counted separately by the side that asked for it, until the answer
/// has been handled.
pub fn snapshot() -> Snapshot {
    observe().snapshot
}

/// Check the page threads and the work they wait for, as one consistent look (see
/// [`snapshot`]). A page's own requests are started and finished by its page thread
/// while it is marked busy, so with every thread's state held, those entries agree
/// with the states. (Requests of workers are not: pages that use workers are
/// reported as such, and the run as not deterministic.)
pub fn observe() -> Observation {
    let threads = live_threads();
    let guards: Vec<_> = threads
        .iter()
        .map(|thread| thread.state.lock().unwrap())
        .collect();
    let queues_empty = threads
        .iter()
        .all(|thread| thread.wake.is_empty() && !(thread.has_queued)());
    let states: Vec<ThreadState> = guards.iter().map(|state| (**state).clone()).collect();
    let report = report();
    drop(guards);
    let quiet = !threads.is_empty() && queues_empty && states.iter().all(|state| state.idle);
    let after = states;
    let snapshot = Snapshot {
        quiet,
        next_timer: after.iter().filter_map(|state| state.next_timer).min(),
        timers: after.iter().map(|state| state.timers).sum(),
        animation_frames: after.iter().any(|state| state.animation_frames),
        next_one_shot: after.iter().filter_map(|state| state.next_one_shot).min(),
        generation: after.iter().map(|state| state.generation).sum(),
        threads: after,
    };
    Observation { snapshot, report }
}
