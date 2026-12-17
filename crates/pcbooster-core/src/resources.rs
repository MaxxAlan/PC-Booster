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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceSuggestion {
    pub pid: u32,
    pub name: String,
    pub pressure_score: u32,
    pub reason: String,
}

/// Rank explicitly allowlisted background applications for manual review.
/// Never closes processes or treats unknown GPU telemetry as proof of idleness.
pub fn suggestions(report: &ResourceReport, allowlist: &[String]) -> Vec<ResourceSuggestion> {
    let mut result = Vec::new();
    for row in &report.processes {
        let p = &row.process;
        if !allowlist.iter().any(|name| name.eq_ignore_ascii_case(&p.name))
            || !p.window_title.trim().is_empty()
            || crate::processes::protected_process(p.pid, &p.exe_path)
        {
            continue;
        }
        let ram = (p.memory_mb.max(0.0) / 32.0).min(40.0);
        let cpu = p.cpu_percent.clamp(0.0, 100.0) * 0.3;
        let vram = (row.dedicated_gpu_bytes.unwrap_or(0) as f64 / 33_554_432.0).min(30.0);
        let score = (ram + cpu + vram).round() as u32;
        if score >= 10 {
            result.push(ResourceSuggestion {
                pid: p.pid,
                name: p.name.clone(),
                pressure_score: score,
                reason: "Allowlisted background application; review before closing".to_string(),
            });
        }
    }
    result.sort_by(|a, b| b.pressure_score.cmp(&a.pressure_score).then(a.pid.cmp(&b.pid)));
    result
}
