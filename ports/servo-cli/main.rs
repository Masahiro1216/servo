/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! servo-cli: load a URL headless, wait until the page has finished what it is
//! doing, and print the page's text. See DESIGN.md.
//!
//! By default the page runs on a virtual clock that only moves when the page is
//! waiting for nothing but time, so that, for the same server answers arriving in the
//! same order, the page is read at the same point every time.

mod auth;
mod login;
mod redact;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::virtual_time;
use servo::{
    Cookie, EventLoopWaker, JSValue, LoadStatus, Preferences, RenderingContext, Servo,
    ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate,
};

const USAGE: &str = "usage: servo-cli <url> [--wait <selector>] [--timeout <secs>] [--budget <secs>] \
                     [--no-virtual-time] [--hidden] [--cookies <file>] [--local-storage <file>] \
                     [--login-pattern <text>]...";

/// Exit code when the page sent us to a sign-in page.
const EXIT_LOGIN_REQUIRED: i32 = 7;

#[derive(Clone)]
struct NoopWaker;
impl EventLoopWaker for NoopWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {}
}

struct Delegate;
impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();
    }
}

struct Options {
    url: url::Url,
    wait: Option<String>,
    /// Real time limit.
    timeout: Duration,
    /// How much page time to give the page (virtual, or real with --no-virtual-time).
    budget: Duration,
    virtual_time: bool,
    /// Page time the text must stay the same for, when periodic work remains.
    settle: Duration,
    /// Real time after which a request (or IndexedDB work) is no longer waited for.
    linger: Duration,
    /// Requests to one URL after which the run stops (runaway polling).
    poll_cap: u32,
    /// Netscape-format cookie file from the user's signed-in browser.
    cookies: Option<std::path::PathBuf>,
    /// `localStorage` file (JSON, origin -> items) from the user's signed-in browser.
    local_storage: Option<std::path::PathBuf>,
    /// Text in a URL that marks a sign-in page, besides the built-in guess.
    login_patterns: Vec<String>,
    /// Also print the text of hidden parts of the page, after the visible text.
    hidden: bool,
}

fn parse_options() -> Options {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut url = None;
    let mut options = Options {
        url: url::Url::parse("about:blank").unwrap(),
        wait: None,
        timeout: Duration::from_secs(30),
        budget: Duration::from_secs(10),
        virtual_time: true,
        settle: Duration::from_secs(2),
        linger: Duration::from_secs(8),
        poll_cap: 50,
        cookies: None,
        local_storage: None,
        login_patterns: Vec::new(),
        hidden: false,
    };
    let seconds = |value: Option<&String>| {
        value
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| *value > 0.0)
            .map(Duration::from_secs_f64)
            .unwrap_or_else(|| usage())
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--wait" => options.wait = Some(it.next().cloned().unwrap_or_else(|| usage())),
            "--timeout" => options.timeout = seconds(it.next()),
            "--budget" => options.budget = seconds(it.next()),
            "--no-virtual-time" => options.virtual_time = false,
            "--hidden" => options.hidden = true,
            "--cookies" => options.cookies = Some(it.next().unwrap_or_else(|| usage()).into()),
            "--local-storage" => {
                options.local_storage = Some(it.next().unwrap_or_else(|| usage()).into())
            },
            "--login-pattern" => options
                .login_patterns
                .push(it.next().cloned().unwrap_or_else(|| usage())),
            _ if arg.starts_with("--") => usage(),
            _ => url = Some(arg.clone()),
        }
    }
    options.url = url
        .and_then(|url| url::Url::parse(&url).ok())
        .unwrap_or_else(|| usage());
    options
}

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

/// Evaluate `script` and spin the event loop until the result arrives.
fn eval(servo: &Servo, webview: &WebView, script: &str, deadline: Instant) -> Option<JSValue> {
    let slot = Rc::new(std::cell::RefCell::new(None));
    let s = slot.clone();
    webview.evaluate_javascript(script, move |r| *s.borrow_mut() = Some(r));
    while slot.borrow().is_none() && Instant::now() < deadline {
        servo.spin_event_loop();
        std::thread::sleep(Duration::from_millis(1));
    }
    slot.borrow_mut().take().and_then(Result::ok)
}

const BODY_TEXT: &str = "document.body ? document.body.innerText : ''";

/// Text the page holds but does not show (`--hidden`).
const HIDDEN_TEXT: &str = include_str!("hidden.js");

#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Nothing left to do.
    Complete,
    /// Only periodic work left, and the text did not change for `settle`.
    Stable,
    /// The budget ran out while the text was still changing.
    Changing,
    /// The real time limit ran out.
    Timeout,
}

impl End {
    fn name(self) -> &'static str {
        match self {
            End::Complete => "complete",
            End::Stable => "stable",
            End::Changing => "changing",
            End::Timeout => "timeout",
        }
    }
}

/// Tracks the page text over page time.
struct TextWatch {
    text: Option<String>,
    /// Page time of the last sample and of the last change.
    sampled_at: Option<Duration>,
    changed_at: Duration,
    real_sampled_at: Instant,
}

impl TextWatch {
    fn sample(&mut self, servo: &Servo, webview: &WebView, now: Duration, deadline: Instant) {
        let text = match eval(servo, webview, BODY_TEXT, deadline) {
            Some(JSValue::String(text)) => Some(text),
            _ => None,
        };
        if text != self.text {
            self.text = text;
            self.changed_at = now;
        }
        self.sampled_at = Some(now);
        self.real_sampled_at = Instant::now();
    }

    fn settled(&self, now: Duration, settle: Duration) -> bool {
        self.sampled_at.is_some() && now.saturating_sub(self.changed_at) >= settle
    }
}

fn main() {
    // Network code expects a process-wide TLS crypto provider (as in servoshell).
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Error initializing crypto provider");

    let options = parse_options();
    let read_file = |path: &std::path::Path, what: &str| {
        std::fs::read_to_string(path).unwrap_or_else(|error| {
            eprintln!(
                "servo-cli: cannot read the {what} file {}: {error}",
                path.display()
            );
            std::process::exit(2);
        })
    };
    let cookies = options.cookies.as_deref().map(|path| {
        auth::parse_cookie_file(&read_file(path, "cookie")).unwrap_or_else(|error| {
            eprintln!("servo-cli: {error}");
            std::process::exit(2);
        })
    });
    let storage_items = options.local_storage.as_deref().map(|path| {
        auth::parse_storage_file(&read_file(path, "localStorage")).unwrap_or_else(|error| {
            eprintln!("servo-cli: {error}");
            std::process::exit(2);
        })
    });
    let started = Instant::now();
    let deadline = started + options.timeout;

    if options.virtual_time {
        virtual_time::enable_virtual_time();
    } else {
        virtual_time::enable_monitoring();
    }

    let rendering_context: Rc<dyn RenderingContext> = Rc::new(
        SoftwareRenderingContext::new(PhysicalSize {
            width: 1280,
            height: 800,
        })
        .expect("software rendering context"),
    );
    rendering_context.make_current().expect("make_current");
    // IntersectionObserver is off by default in Servo, but common in SPAs (lazy
    // loading, infinite lists); without it such pages throw before rendering.
    let preferences = Preferences {
        dom_intersection_observer_enabled: true,
        ..Preferences::default()
    };
    let servo = ServoBuilder::default()
        .preferences(preferences)
        .event_loop_waker(Box::new(NoopWaker))
        .build();
    // Open a blank page first, so the signed-in state is in place before the page
    // asks for anything.
    let webview = WebViewBuilder::new(&servo, rendering_context.clone())
        .delegate(Rc::new(Delegate))
        .build();
    // A load sent before the blank page is ready is dropped, so wait for it.
    while webview.load_status() != LoadStatus::Complete && Instant::now() < deadline {
        servo.spin_event_loop();
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut signed_in_state = Vec::new();
    if let Some(cookies) = &cookies {
        let mut set = 0;
        for line in cookies {
            let mut builder = Cookie::build((line.name.clone(), line.value.clone()))
                .path(line.path.clone())
                .secure(line.secure)
                .http_only(line.http_only);
            if line.include_subdomains {
                builder = builder.domain(line.host.clone());
            }
            let scheme = if !line.secure && options.url.scheme() == "http" {
                "http"
            } else {
                "https"
            };
            let Ok(mut url) = url::Url::parse(&format!("{scheme}://{}{}", line.host, line.path))
            else {
                continue;
            };
            if Some(line.host.as_str()) == options.url.host_str() {
                let _ = url.set_port(options.url.port());
            }
            servo
                .site_data_manager()
                .set_cookie_for_url(url, builder.build(), None);
            set += 1;
        }
        signed_in_state.push(format!("{set} cookies"));
    }
    if let Some(items) = &storage_items {
        let mut set = 0;
        for item in items {
            let Ok(origin) = url::Url::parse(&item.origin) else {
                eprintln!("servo-cli: localStorage file: an origin is not a URL");
                std::process::exit(2);
            };
            if servo.site_data_manager().set_local_storage_item(
                webview.id(),
                origin,
                item.key.clone(),
                item.value.clone(),
            ) {
                set += 1;
            }
        }
        signed_in_state.push(format!("{set} of {} localStorage items", items.len()));
    }
    webview.load(options.url.clone());
    let load_started = Instant::now();
    let on_target = || webview.url().is_some_and(|url| url.scheme() != "about");
    // The load event never came, and the page was read without it.
    let mut read_before_load = false;

    // Page time: virtual, or real time since start.
    let page_now = || {
        if options.virtual_time {
            virtual_time::elapsed()
        } else {
            started.elapsed()
        }
    };

    let mut watch = TextWatch {
        text: None,
        sampled_at: None,
        changed_at: Duration::ZERO,
        real_sampled_at: Instant::now(),
    };
    let mut lingering: BTreeSet<String> = BTreeSet::new();
    let mut lingering_async = false;
    let mut notes: Vec<String> = Vec::new();
    let mut budget_start: Option<Duration> = None;

    let end = loop {
        servo.spin_event_loop();
        std::thread::sleep(Duration::from_millis(1));

        if Instant::now() >= deadline {
            break End::Timeout;
        }
        if !on_target() {
            continue;
        }

        // One consistent look at the threads and the work they wait for.
        let virtual_time::Observation { snapshot, report } = virtual_time::observe();
        slow_check_for_tests();

        // Requests and IndexedDB work still waited for. Ones that take too long (in real
        // time) are dropped from the wait; the run is then not deterministic.
        for request in report.requests.values() {
            if !request.stream && request.started.elapsed() >= options.linger {
                lingering.insert(request.url.clone());
            }
        }
        let waiting_requests = report
            .requests
            .values()
            .filter(|request| !request.stream && !lingering.contains(&request.url))
            .count();
        if report.async_operations > 0
            && report
                .async_operations_changed
                .is_some_and(|changed| changed.elapsed() >= options.linger)
        {
            lingering_async = true;
        }
        let waiting_async = report.async_operations > 0 && !lingering_async;
        let waiting = waiting_requests > 0 || waiting_async;

        // Wait for the load event, unless what holds it back takes too long: a
        // resource that never arrives (also ones not in the request table, such as
        // a frame's document) must not keep the page from being read.
        if webview.load_status() != LoadStatus::Complete {
            let given_up = snapshot.quiet && !waiting && load_started.elapsed() >= options.linger;
            if !given_up {
                continue;
            }
            if !read_before_load {
                read_before_load = true;
                notes.push(format!(
                    "the load event did not come within {} s; read without it",
                    options.linger.as_secs()
                ));
            }
        }
        let budget_start = *budget_start.get_or_insert_with(page_now);
        let now = page_now();

        // A one-shot timer due within the budget: the page will change then, so it is
        // not stable yet. Intervals and chains of timeouts do not count.
        let one_shot_pending = snapshot.next_one_shot.is_some_and(|due| {
            let due = if options.virtual_time {
                virtual_time::since_origin(due)
            } else {
                due.saturating_duration_since(started)
            };
            due <= budget_start + options.budget
        });
        // The same test for a later look, without updating what was dropped.
        let still_waiting = |report: &virtual_time::Report| {
            report
                .requests
                .values()
                .any(|request| !request.stream && !lingering.contains(&request.url)) ||
                (report.async_operations > 0 && !lingering_async)
        };

        // Runaway polling: stop at the cap.
        if let Some((url, count)) = report
            .requests_per_url
            .iter()
            .find(|(_, count)| **count >= options.poll_cap)
        {
            notes.push(format!("poll-cap: {count} requests to {url}"));
            watch.sample(&servo, &webview, now, deadline);
            break if watch.settled(now, options.settle) {
                End::Stable
            } else {
                End::Changing
            };
        }

        let wait_found = || match &options.wait {
            None => true,
            Some(selector) => matches!(
                eval(
                    &servo,
                    &webview,
                    &format!("document.querySelector({}) !== null", js_quote(selector)),
                    deadline,
                ),
                Some(JSValue::Boolean(true))
            ),
        };

        if snapshot.quiet && !waiting {
            let nothing_scheduled = snapshot.timers == 0 && !snapshot.animation_frames;
            let due_for_sample = watch
                .sampled_at
                .is_none_or(|at| now.saturating_sub(at) >= Duration::from_millis(100));
            if due_for_sample && !nothing_scheduled {
                watch.sample(&servo, &webview, now, deadline);
            }
            if nothing_scheduled {
                // Reading the text wakes the page thread once (one wake-up and one
                // sleep). If anything else ran since the look above, it is not done:
                // look again.
                let threads = snapshot.threads.len();
                let generation = snapshot.generation;
                watch.sample(&servo, &webview, now, deadline);
                // The answer can arrive just before the thread goes back to sleep.
                let mut after = virtual_time::observe();
                let settle_by = Instant::now() + Duration::from_millis(50);
                while !after.snapshot.quiet &&
                    after.snapshot.generation < generation + 2 &&
                    Instant::now() < settle_by
                {
                    servo.spin_event_loop();
                    std::thread::sleep(Duration::from_millis(1));
                    after = virtual_time::observe();
                }
                let unchanged = after.snapshot.quiet &&
                    after.snapshot.threads.len() == threads &&
                    after.snapshot.generation == generation + 2 &&
                    after.snapshot.timers == 0 &&
                    !after.snapshot.animation_frames &&
                    !still_waiting(&after.report);
                if unchanged && wait_found() {
                    break End::Complete;
                }
                continue;
            }
            if !nothing_scheduled &&
                !one_shot_pending &&
                watch.settled(now, options.settle) &&
                wait_found()
            {
                break End::Stable;
            }
            if now.saturating_sub(budget_start) >= options.budget {
                break if watch.settled(now, options.settle) {
                    End::Stable
                } else {
                    End::Changing
                };
            }
            if options.virtual_time {
                // Only time is left: move the clock to the next timer.
                // Never past the end of the budget: a timer set a day ahead is not
                // something a reader would wait for.
                let next = snapshot
                    .next_timer
                    .filter(|next| *next > now)
                    .unwrap_or(now + Duration::from_millis(4))
                    .min(budget_start + options.budget);
                // Nor past the point where the text will have settled, so that a
                // page whose text stopped changing ends there.
                let settle_point = watch.changed_at + options.settle;
                let next = if settle_point > now {
                    next.min(settle_point)
                } else {
                    next
                };
                virtual_time::advance_to(next);
            }
            continue;
        }

        // Busy, or waiting for the network: the page may never go quiet (endless
        // tasks), so also watch the text every so often.
        if !waiting && watch.real_sampled_at.elapsed() >= Duration::from_millis(250) {
            watch.sample(&servo, &webview, now, deadline);
            if !one_shot_pending && watch.settled(now, options.settle) && wait_found() {
                break End::Stable;
            }
            if now.saturating_sub(budget_start) >= options.budget {
                break if watch.settled(now, options.settle) {
                    End::Stable
                } else {
                    End::Changing
                };
            }
        }
    };

    let text = match eval(
        &servo,
        &webview,
        BODY_TEXT,
        Instant::now() + Duration::from_secs(5),
    ) {
        Some(JSValue::String(text)) => text,
        other => {
            eprintln!("servo-cli: could not read page text: {other:?}");
            std::process::exit(1);
        },
    };
    let hidden_text = if options.hidden {
        match eval(
            &servo,
            &webview,
            HIDDEN_TEXT,
            Instant::now() + Duration::from_secs(10),
        ) {
            Some(JSValue::String(hidden)) => Some(hidden),
            other => {
                eprintln!("servo-cli: could not read the hidden text: {other:?}");
                std::process::exit(1);
            },
        }
    } else {
        None
    };
    let wait_missing = options.wait.as_ref().is_some_and(|selector| {
        !matches!(
            eval(
                &servo,
                &webview,
                &format!("document.querySelector({}) !== null", js_quote(selector)),
                Instant::now() + Duration::from_secs(5),
            ),
            Some(JSValue::Boolean(true))
        )
    });
    // Did the page send us to a sign-in page?
    let last_url = webview.url();
    let login_required = last_url
        .as_ref()
        .is_some_and(|last| auth::login_required(&options.url, last, &options.login_patterns));
    let last_url_shown = last_url
        .as_ref()
        .map(auth::without_query)
        .unwrap_or_default();

    // A sign-in page is not the page asked for: print nothing, so that a caller
    // never mistakes it for the content.
    if !login_required {
        println!("{text}");
    }
    if let Some(hidden) = hidden_text.as_ref().filter(|_| !login_required) {
        println!("\n--- hidden content (on the page but not shown) ---");
        if hidden.is_empty() {
            println!("(none)");
        } else {
            println!("{hidden}");
        }
    }


    // What was left, and what went wrong.
    let snapshot = virtual_time::snapshot();
    let report = virtual_time::report();
    if lingering_async {
        notes.push("lingering IndexedDB work was not waited for".into());
    }
    notes.extend(report.notes.iter().cloned());
    let deterministic = options.virtual_time &&
        lingering.is_empty() &&
        !lingering_async &&
        !read_before_load &&
        report.forced_advances == 0 &&
        // Workers, event streams and WebSockets run on real time.
        report.uses.is_empty() &&
        end != End::Timeout;
    // Everything below is printed: URLs lose their query and fragment, which can
    // carry tokens.
    let shown = |text: &str| redact::without_url_secrets(text);
    let shown_list = |items: &mut dyn Iterator<Item = &String>| {
        items
            .map(|item| shown(item))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    };
    let pending_requests = shown_list(
        &mut report
            .requests
            .values()
            .filter(|request| !request.stream)
            .map(|request| &request.url),
    );
    let streams = shown_list(
        &mut report
            .requests
            .values()
            .filter(|request| request.stream)
            .map(|request| &request.url),
    );
    let lingering = shown_list(&mut lingering.iter());
    let notes: Vec<String> = notes.iter().map(|note| shown(note)).collect();
    let uses: Vec<String> = report.uses.iter().map(|used| shown(used)).collect();
    let problems: Vec<(String, String)> = report
        .problems
        .iter()
        .map(|(kind, detail)| (kind.clone(), shown(detail)))
        .collect();
    let ok = report.problems.is_empty();
    let real_ms = started.elapsed().as_millis();
    let virtual_ms = if options.virtual_time {
        virtual_time::elapsed().as_millis()
    } else {
        real_ms
    };

    eprintln!(
        "servo-cli: ended {} after {virtual_ms} ms of page time ({}), {real_ms} ms real",
        end.name(),
        if options.virtual_time {
            "virtual"
        } else {
            "real"
        },
    );
    if !deterministic {
        eprintln!("servo-cli: no determinism guarantee for this run");
    }
    let left = [
        (!pending_requests.is_empty())
            .then(|| format!("requests: {}", pending_requests.join(", "))),
        (!streams.is_empty()).then(|| format!("open streams: {}", streams.join(", "))),
        (snapshot.timers > 0).then(|| format!("timers: {}", snapshot.timers)),
        snapshot
            .animation_frames
            .then(|| "animation frames or CSS animations".to_owned()),
        (report.async_operations > 0)
            .then(|| format!("IndexedDB operations: {}", report.async_operations)),
    ];
    for line in left.iter().flatten() {
        eprintln!("servo-cli: still pending: {line}");
    }
    for url in &lingering {
        eprintln!("servo-cli: not waited for (no answer in time): {url}");
    }
    for used in &uses {
        eprintln!("servo-cli: the page uses {used}; its work may continue after this read");
    }
    for (kind, detail) in &problems {
        eprintln!("servo-cli: problem: {kind}: {detail}");
    }
    for note in &notes {
        eprintln!("servo-cli: note: {note}");
    }
    if !signed_in_state.is_empty() {
        eprintln!(
            "servo-cli: signed-in state loaded: {}",
            signed_in_state.join(", ")
        );
    }
    if login_required {
        eprintln!(
            "servo-cli: login required: the page ended at the sign-in page {last_url_shown}; \
             sign in in your browser and export fresh cookies or localStorage"
        );
    }
    if wait_missing {
        eprintln!(
            "servo-cli: {} never appeared",
            options.wait.as_deref().unwrap_or_default()
        );
    }

    let json = format!(
        "{{\"end\":{},\"ok\":{ok},\"login_required\":{login_required},\"last_url\":{},\
         \"deterministic\":{deterministic},\"virtual_time\":{},\
         \"page_ms\":{virtual_ms},\"real_ms\":{real_ms},\"pending\":{{\"requests\":{},\
         \"streams\":{},\"timers\":{},\"animation_frames\":{},\"async_operations\":{}}},\
         \"lingering\":{},\"problems\":[{}],\"uses\":{},\"notes\":{}}}",
        js_quote(end.name()),
        js_quote(&last_url_shown),
        options.virtual_time,
        json_list(&pending_requests),
        json_list(&streams),
        snapshot.timers,
        snapshot.animation_frames,
        report.async_operations,
        json_list(&lingering),
        problems
            .iter()
            .map(|(kind, detail)| format!(
                "{{\"kind\":{},\"detail\":{}}}",
                js_quote(kind),
                js_quote(detail)
            ))
            .collect::<Vec<_>>()
            .join(","),
        json_list(&uses),
        json_list(&notes),
    );
    eprintln!("servo-cli-report {json}");

    let code = if login_required {
        EXIT_LOGIN_REQUIRED
    } else if wait_missing {
        3
    } else if !ok {
        6
    } else {
        match end {
            End::Complete | End::Stable => 0,
            End::Changing => 4,
            End::Timeout => 5,
        }
    };
    std::process::exit(code);
}

/// Tests only: `SERVO_CLI_TEST_SLOW_CHECK_MS` sleeps right after the page threads
/// were checked, to widen the gap a race would need.
fn slow_check_for_tests() {
    static DELAY: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    let delay = DELAY.get_or_init(|| {
        std::env::var("SERVO_CLI_TEST_SLOW_CHECK_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis)
    });
    if let Some(delay) = delay {
        std::thread::sleep(*delay);
    }
}

fn json_list(items: &[String]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|item| js_quote(item))
            .collect::<Vec<_>>()
            .join(",")
    )
}

/// Quote a string as a JS (and JSON) string literal.
fn js_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
