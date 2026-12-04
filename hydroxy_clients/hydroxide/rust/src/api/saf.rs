use flutter_rust_bridge::frb;

use crate::{
    api::types::{FrbSafDirEntry, FrbSafRequest},
    frb_generated::StreamSink,
    saf_bridge::{SafBridgeResponse, complete_pending, register_sink},
};

/// Registers the Dart/Kotlin SAF filesystem bridge stream (Android).
pub fn register_saf_bridge(sink: StreamSink<FrbSafRequest>) {
    register_sink(sink);
}

/// Completes a pending SAF filesystem request from Dart/Kotlin.
#[frb(sync)]
pub fn complete_saf_request(
    request_id: u64,
    fd: i32,
    bool_result: bool,
    entries: Vec<FrbSafDirEntry>,
    error: Option<String>,
) {
    complete_pending(
        request_id,
        SafBridgeResponse {
            fd,
            bool_result,
            entries,
            error,
        },
    );
}
