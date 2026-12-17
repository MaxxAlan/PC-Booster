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
    pub adapters: Option<Vec<gpu::GpuAdapterMemory>>,
    pub nvidia_memory: Option<Vec<gpu::NvidiaMemory>>,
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
    let adapters = match gpu::adapter_memory() {
        Ok(rows) if !rows.is_empty() => Some(rows),
        Ok(_) => {
            warnings.push("GPU adapters: no counters returned".to_string());
            None
        }
        Err(error) => {
            warnings.push(format!("GPU adapters: {error}"));
            None
        }
    };
    ResourceReport {
        nvidia_memory: gpu::nvidia_memory().ok(),
        adapters,
        memory: processes::memory_status(),
        processes,
        warnings,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceSuggestion {
    pub pid: u32,
    pub name: String,
    pub pressure_score: u32,
    pub observed_vram_bytes: Option<u64>,
    pub reason: String,
}

/// Rank explicitly allowlisted background applications for manual review.
/// Never closes processes or treats unknown GPU telemetry as proof of idleness.
pub fn suggestions(report: &ResourceReport, allowlist: &[String]) -> Vec<ResourceSuggestion> {
    suggestions_for_mode(report, allowlist, WorkloadMode::Balanced)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadMode {
    Balanced,
    Gaming,
    Ai,
    Developer,
}

impl WorkloadMode {
    fn weights(self) -> (f64, f64, f64) {
        match self {
            Self::Balanced => (40.0, 30.0, 30.0),
            Self::Gaming => (25.0, 35.0, 40.0),
            Self::Ai => (30.0, 15.0, 55.0),
            Self::Developer => (50.0, 40.0, 10.0),
        }
    }
}

pub fn suggestions_for_mode(
    report: &ResourceReport,
    allowlist: &[String],
    mode: WorkloadMode,
) -> Vec<ResourceSuggestion> {
    let (ram_weight, cpu_weight, vram_weight) = mode.weights();
    let mut result = Vec::new();
    for row in &report.processes {
        let p = &row.process;
        if !allowlist.iter().any(|name| name.eq_ignore_ascii_case(&p.name))
            || !p.window_title.trim().is_empty()
            || crate::processes::protected_process(p.pid, &p.exe_path)
        {
            continue;
        }
        // AI mode is conservative: unknown or active GPU workloads are not candidates.
        if matches!(mode, WorkloadMode::Ai)
            && (row.busiest_gpu_engine_percent != Some(0)
                || row.dedicated_gpu_bytes.is_none())
        {
            continue;
        }
        let ram = (p.memory_mb.max(0.0) / 1280.0).min(1.0) * ram_weight;
        let cpu = p.cpu_percent.clamp(0.0, 100.0) / 100.0 * cpu_weight;
        let vram = (row.dedicated_gpu_bytes.unwrap_or(0) as f64 / 1_006_632_960.0).min(1.0) * vram_weight;
        let score = (ram + cpu + vram).round() as u32;
        if score >= 10 {
            result.push(ResourceSuggestion {
                pid: p.pid,
                name: p.name.clone(),
                pressure_score: score,
                observed_vram_bytes: row.dedicated_gpu_bytes,
                reason: "Allowlisted background application; review before closing".to_string(),
            });
        }
    }
    result.sort_by(|a, b| b.pressure_score.cmp(&a.pressure_score).then(a.pid.cmp(&b.pid)));
    result
}

#[cfg(test)]
mod workload_tests {
    use super::*;

    #[test]
    fn weights_sum_to_one_hundred() {
        for mode in [WorkloadMode::Balanced, WorkloadMode::Gaming, WorkloadMode::Ai, WorkloadMode::Developer] {
            let (ram, cpu, vram) = mode.weights();
            assert_eq!(ram + cpu + vram, 100.0);
        }
    }
}
