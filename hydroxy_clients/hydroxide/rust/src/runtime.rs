use std::sync::{Arc, OnceLock};

use hydroxy_engine::{control::TorrentControlRegistry, stats::stats_registry::StatsRegistry};

pub struct EngineRuntimeState {
    pub stats: Arc<StatsRegistry>,
    pub controls: Arc<TorrentControlRegistry>,
    pub runtime: tokio::runtime::Runtime,
}

static ENGINE_STATE: OnceLock<EngineRuntimeState> = OnceLock::new();

pub fn get_engine_state() -> Option<&'static EngineRuntimeState> {
    ENGINE_STATE.get()
}

pub fn set_engine_state(state: EngineRuntimeState) {
    let _ = ENGINE_STATE.set(state);
}

pub fn is_initialized() -> bool {
    ENGINE_STATE.get().is_some()
}
