//! Read-only combined resource inventory. Missing GPU telemetry is not zero.
use crate::{gpu, processes};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceRow {
    pub process: processes::ProcessInfo,
    pub dedicated_gpu_bytes: Option<u64>,
    pub shared_gpu_bytes: Option<u64>,
    pub busiest_gpu_engine_percent: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceReport {
    pub memory: processes::MemoryStatus,
    pub processes: Vec<ResourceRow>,
    pub warnings: Vec<String>,
}

pub fn collect(sample_seconds: f64) -> ResourceReport {
    let mut warnings = Vec::new();
    let memory = match gpu::process_memory() {
        Ok(rows) => rows.into_iter().map(|row| (row.pid, row)).collect::<BTreeMap<_, _>>(),
        Err(error) => {
            warnings.push(format!("GPU memory: {error}"));
            BTreeMap::new()
        }
    };
    let engines = match gpu::process_engines() {
        Ok(rows) => rows.into_iter().map(|row| (row.pid, row)).collect::<BTreeMap<_, _>>(),
        Err(error) => {
            warnings.push(format!("GPU engines: {error}"));
            BTreeMap::new()
        }
    };
    let processes = processes::processes(sample_seconds)
        .into_iter()
        .map(|process| {
            let gpu_memory = memory.get(&process.pid);
            let gpu_engine = engines.get(&process.pid);
            ResourceRow {
                dedicated_gpu_bytes: gpu_memory.map(|row| row.dedicated_bytes),
                shared_gpu_bytes: gpu_memory.map(|row| row.shared_bytes),
                busiest_gpu_engine_percent: gpu_engine.map(|row| row.busiest_engine_percent),
                process,
            }
        })
        .collect();
    ResourceReport {
        memory: processes::memory_status(),
        processes,
        warnings,
    }
}
