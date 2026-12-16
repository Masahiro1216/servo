/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use content_security_policy::Violation;
use js::context::JSContext;
use net_traits::request::RequestId;
use net_traits::{
    BoxedFetchCallback, FetchMetadata, FetchResponseMsg, Metadata, NetworkError,
    ResourceFetchTiming, ResourceTimingType,
};
use servo_url::ServoUrl;

use crate::dom::bindings::inheritance::Castable;
use crate::dom::globalscope::GlobalScope;
use crate::dom::performance::performanceentry::PerformanceEntry;
use crate::dom::performance::performanceresourcetiming::{
    InitiatorType, PerformanceResourceTiming,
};
use crate::tasks::task_source::SendableTaskSource;

pub(crate) trait ResourceTimingListener {
    fn resource_timing_information(&self) -> (InitiatorType, ServoUrl);
}

pub(crate) fn submit_timing<T: ResourceTimingListener>(
    cx: &mut JSContext,
    global: &GlobalScope,
    listener: &T,
    result: &Result<(), NetworkError>,
    resource_timing: &ResourceFetchTiming,
) {
    // https://www.w3.org/TR/resource-timing/#resources-included-in-the-performanceresourcetiming-interface
    // If a resource fetch is aborted because it failed a fetch precondition
    // (e.g. mixed content, CORS restriction, CSP policy, etc), then this resource
    // will not be included as a PerformanceResourceTiming object in
    // the Performance Timeline.
    if let Err(error) = &result &&
        error.is_permanent_failure()
    {
        return;
    }

    // Resource timings should only be submitted for the initial preload request,
    // not for the request that consumes the preload: https://github.com/whatwg/html/issues/12047
    if resource_timing.preloaded {
        return;
    }
    // TODO Resources for which the fetch was initiated, but was later aborted
    // (e.g. due to a network error) MAY be included as PerformanceResourceTiming
    // objects in the Performance Timeline and MUST contain initialized attribute
    // values for processed substeps of the processing model.
    if resource_timing.timing_type != ResourceTimingType::Resource &&
        resource_timing.timing_type != ResourceTimingType::Error
    {
        warn!(
            "Submitting non-resource ({:?}) timing as resource",
            resource_timing.timing_type
        );
        return;
    }

    let (initiator_type, url) = listener.resource_timing_information();
    if initiator_type == InitiatorType::Other {
        warn!("Ignoring InitiatorType::Other resource {:?}", url);
        return;
    }

    submit_timing_data(cx, global, url, initiator_type, resource_timing);
}

pub(crate) fn submit_timing_data(
    cx: &mut JSContext,
    global: &GlobalScope,
    url: ServoUrl,
    initiator_type: InitiatorType,
    resource_timing: &ResourceFetchTiming,
) {
    let performance_entry =
        PerformanceResourceTiming::new(cx, global, url, initiator_type, resource_timing);
    global
        .performance(cx)
        .queue_entry(performance_entry.upcast::<PerformanceEntry>());
}

/// Check status from the optional response metadata, treating a
/// missing status as a resource load error.
pub(crate) fn check_response_status(metadata: Option<&Metadata>) -> Result<(), NetworkError> {
    let Some(status) = metadata.map(|metadata| &metadata.status) else {
        return Err(NetworkError::ResourceLoadError(
            "No http status code received".to_owned(),
        ));
    };
    if status.is_success() {
        Ok(())
    } else {
        Err(NetworkError::ResourceLoadError(format!(
            "HTTP error code {}",
            status.code()
        )))
    }
}

pub(crate) trait FetchResponseListener: Send + 'static {
    /// A gating mechanism that runs before invoking the listener methods on the target
    /// thread. If the `should_invoke` method returns false, the listener does not receive
    /// the notification.
    fn should_invoke(&self) -> bool {
        true
    }

    fn process_request_body(&mut self, global: &GlobalScope, request_id: RequestId);
    fn process_response(
        &mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        request_id: RequestId,
        metadata: Result<FetchMetadata, NetworkError>,
    );
    fn process_response_chunk(
        &mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        request_id: RequestId,
        chunk: Bytes,
    );
    fn process_response_eof(
        self,
        cx: &mut JSContext,
        global: &GlobalScope,
        request_id: RequestId,
        response: Result<(), NetworkError>,
        timing: ResourceFetchTiming,
    );
    fn process_csp_violations(
        &mut self,
        cx: &mut js::context::JSContext,
        global: &GlobalScope,
        request_id: RequestId,
        violations: Vec<Violation>,
    );

    fn process_content_length(&mut self, _request_id: RequestId, _size: usize) {}
}

/// Record a failed request for `servo_base::virtual_time` (HTTP error status or network
/// error; cancellations do not count).
fn note_request_failure(message: &FetchResponseMsg) {
    let (request_id, reason) = match message {
        FetchResponseMsg::ProcessResponse(request_id, Ok(metadata)) => {
            let metadata = match metadata {
                FetchMetadata::Unfiltered(metadata) => metadata,
                FetchMetadata::Filtered { unsafe_, .. } => unsafe_,
            };
            let code = metadata.status.raw_code();
            if code < 400 {
                return;
            }
            (request_id, format!("HTTP {code}"))
        },
        FetchResponseMsg::ProcessResponse(request_id, Err(error)) |
        FetchResponseMsg::ProcessResponseEOF(request_id, Err(error), _) => {
            if matches!(error, NetworkError::LoadCancelled) {
                return;
            }
            (request_id, format!("{error:?}"))
        },
        _ => return,
    };
    servo_base::virtual_time::request_failed(&format!("{request_id:?}"), reason);
}

/// An off-thread sink for async network event tasks. All such events are forwarded to
/// a target thread, where they are invoked on the provided context object.
pub(crate) struct NetworkListener<Listener: FetchResponseListener> {
    pub(crate) context: Arc<Mutex<Option<Listener>>>,
    pub(crate) task_source: SendableTaskSource,
}

impl<Listener: FetchResponseListener> NetworkListener<Listener> {
    pub(crate) fn new(context: Listener, task_source: SendableTaskSource) -> Self {
        Self {
            context: Arc::new(Mutex::new(Some(context))),
            task_source,
        }
    }

    pub(crate) fn notify(&mut self, message: FetchResponseMsg) {
        let context = self.context.clone();

        self.task_source
            .queue(task!(network_listener_response: move |cx| {
                let mut context = context.lock().unwrap();
                let Some(fetch_listener) = &mut *context else {
                    return;
                };

                // Note: This relies on the task queue to properly enter the realm of the global
                // scope of a task before running it.
                let Some(global) = GlobalScope::current() else {
                    return;
                };

                let is_eof = matches!(message, FetchResponseMsg::ProcessResponseEOF(..));
                let request_id = message.request_id();
                if servo_base::virtual_time::monitoring() {
                    note_request_failure(&message);
                }

                if fetch_listener.should_invoke() {
                    match message {
                        FetchResponseMsg::ProcessRequestBody(request_id) => {
                            fetch_listener.process_request_body(&global, request_id)
                        },
                        FetchResponseMsg::ProcessResponse(request_id, meta) => {
                            fetch_listener.process_response(cx, &global, request_id, meta)
                        },
                        FetchResponseMsg::ProcessResponseChunk(request_id, data) => {
                            fetch_listener.process_response_chunk(cx, &global, request_id, data)
                        },
                        FetchResponseMsg::ProcessResponseEOF(request_id, result, timing) => {
                            if let Some(fetch_listener) = context.take() {
                                fetch_listener.process_response_eof(cx, &global, request_id, result, timing);
                            };
                        },
                        FetchResponseMsg::ProcessCspViolations(request_id, violations) => {
                            fetch_listener.process_csp_violations(cx, &global, request_id, violations)
                        },
                        FetchResponseMsg::ProcessContentLength(request_id, size) => { fetch_listener.process_content_length(request_id, size) },
                    }
                }

                if is_eof {
                    global
                        .fetch_group_mut()
                        .mark_fetch_request_as_done(&request_id);
                    servo_base::virtual_time::request_finished(&format!("{request_id:?}"));
                }
            }));
    }

    pub(crate) fn into_callback(mut self) -> BoxedFetchCallback {
        Box::new(move |response_msg| self.notify(response_msg))
    }
}
