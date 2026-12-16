/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Minimal Servo-based fetcher (step 1 of the Servo path): load a URL
//! headless, wait for a CSS selector, print the page's text content.
//!
//! usage: servo-md <url> [--wait <selector>] [--timeout <secs>]

use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    EventLoopWaker, JSValue, LoadStatus, Preferences, RenderingContext, Servo, ServoBuilder,
    SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate,
};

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

fn main() {
    // Network code expects a process-wide TLS crypto provider (as in servoshell).
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Error initializing crypto provider");

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut url = None;
    let mut wait = None;
    let mut timeout = 30u64;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--wait" => wait = it.next().cloned(),
            "--timeout" => timeout = it.next().and_then(|v| v.parse().ok()).unwrap_or(timeout),
            _ => url = Some(a.clone()),
        }
    }
    let Some(url) = url.and_then(|u| url::Url::parse(&u).ok()) else {
        eprintln!("usage: servo-md <url> [--wait <selector>] [--timeout <secs>]");
        std::process::exit(2);
    };
    let deadline = Instant::now() + Duration::from_secs(timeout);

    let rendering_context: Rc<dyn RenderingContext> = Rc::new(
        SoftwareRenderingContext::new(PhysicalSize { width: 1280, height: 800 })
            .expect("software rendering context"),
    );
    rendering_context.make_current().expect("make_current");
    let servo = ServoBuilder::default()
        .preferences(Preferences::default())
        .event_loop_waker(Box::new(NoopWaker))
        .build();
    let webview = WebViewBuilder::new(&servo, rendering_context.clone())
        .delegate(Rc::new(Delegate))
        .url(url)
        .build();

    while webview.load_status() != LoadStatus::Complete && Instant::now() < deadline {
        servo.spin_event_loop();
        std::thread::sleep(Duration::from_millis(1));
    }

    if let Some(sel) = &wait {
        let probe = format!(
            "document.querySelector({}) !== null",
            serde_quote(sel)
        );
        loop {
            if matches!(eval(&servo, &webview, &probe, deadline), Some(JSValue::Boolean(true))) {
                break;
            }
            if Instant::now() >= deadline {
                eprintln!("timeout waiting for {sel}");
                std::process::exit(3);
            }
            let pause = Instant::now() + Duration::from_millis(200);
            while Instant::now() < pause {
                servo.spin_event_loop();
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    match eval(&servo, &webview, "document.body ? document.body.innerText : ''", deadline) {
        Some(JSValue::String(text)) => println!("{text}"),
        other => {
            eprintln!("could not read page text: {other:?}");
            std::process::exit(1);
        }
    }
}

/// Quote a string as a JS string literal.
fn serde_quote(s: &str) -> String {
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
