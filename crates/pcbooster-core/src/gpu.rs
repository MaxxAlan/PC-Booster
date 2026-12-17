//! Windows WDDM per-process GPU memory counters (read-only).
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuProcessMemory {
    pub pid: u32,
    pub dedicated_bytes: u64,
    pub shared_bytes: u64,
}

fn parse_rows(output: &str) -> Vec<GpuProcessMemory> {
    let mut rows = BTreeMap::<u32, GpuProcessMemory>::new();
    for line in output.lines() {
        let mut fields = line.trim().split('|');
        let Some(pid) = fields.next().and_then(|v| v.parse::<u32>().ok()) else { continue };
        let Some(dedicated) = fields.next().and_then(|v| v.parse::<u64>().ok()) else { continue };
        let Some(shared) = fields.next().and_then(|v| v.parse::<u64>().ok()) else { continue };
        if fields.next().is_some() { continue; }
        let row = rows.entry(pid).or_insert(GpuProcessMemory {
            pid, dedicated_bytes: 0, shared_bytes: 0,
        });
        row.dedicated_bytes = row.dedicated_bytes.saturating_add(dedicated);
        row.shared_bytes = row.shared_bytes.saturating_add(shared);
    }
    rows.into_values().collect()
}

/// Query WDDM counters. Unsupported drivers return an error, not fake zero usage.
pub fn process_memory() -> anyhow::Result<Vec<GpuProcessMemory>> {
    let script = r#"$ErrorActionPreference = 'Stop'
Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory | ForEach-Object {
    if ($_.Name -match '^pid_(\d+)_') {
        '{0}|{1}|{2}' -f $Matches[1], $_.DedicatedUsage, $_.SharedUsage
    }
}"#;
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()?;
    anyhow::ensure!(output.status.success(), "GPU counters unavailable: {}", String::from_utf8_lossy(&output.stderr));
    Ok(parse_rows(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aggregates_adapters_and_ignores_invalid_rows() {
        let rows = parse_rows("42|100|20\n42|50|10\ninvalid\n7|1|2");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].pid, 42);
        assert_eq!(rows[1].dedicated_bytes, 150);
        assert_eq!(rows[1].shared_bytes, 30);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuProcessEngine {
    pub pid: u32,
    /// Highest utilization among this process's GPU engines, not total adapter load.
    pub busiest_engine_percent: u32,
}

fn parse_engines(output: &str) -> Vec<GpuProcessEngine> {
    let mut rows = BTreeMap::<u32, u32>::new();
    for line in output.lines() {
        let Some((pid, usage)) = line.trim().split_once('|') else {
            continue;
        };
        let (Ok(pid), Ok(usage)) = (pid.parse::<u32>(), usage.parse::<u32>()) else {
            continue;
        };
        let usage = usage.min(100);
        rows.entry(pid).and_modify(|v| *v = (*v).max(usage)).or_insert(usage);
    }
    rows.into_iter().map(|(pid, busiest_engine_percent)| GpuProcessEngine {
        pid, busiest_engine_percent,
    }).collect()
}

/// Read per-process WDDM engine activity without summing parallel engines.
pub fn process_engines() -> anyhow::Result<Vec<GpuProcessEngine>> {
    let script = r#"$ErrorActionPreference = 'Stop'
Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine | ForEach-Object {
    if ($_.Name -match '^pid_(\d+)_') {
        '{0}|{1}' -f $Matches[1], $_.UtilizationPercentage
    }
}"#;
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "GPU engine counters unavailable: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(parse_engines(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(test)]
mod engine_tests {
    use super::*;

    #[test]
    fn parallel_engines_are_not_summed() {
        let rows = parse_engines("42|70\n42|60\n7|120\ninvalid");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].busiest_engine_percent, 100);
        assert_eq!(rows[1].busiest_engine_percent, 70);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuAdapterMemory {
    pub adapter: String,
    pub dedicated_bytes: u64,
    pub shared_bytes: u64,
}

fn parse_adapters(output: &str) -> Vec<GpuAdapterMemory> {
    output.lines().filter_map(|line| {
        let mut fields = line.trim().split('|');
        let adapter = fields.next()?.to_owned();
        let dedicated_bytes = fields.next()?.parse().ok()?;
        let shared_bytes = fields.next()?.parse().ok()?;
        if adapter.is_empty() || fields.next().is_some() { return None; }
        Some(GpuAdapterMemory { adapter, dedicated_bytes, shared_bytes })
    }).collect()
}

/// Adapter-level WDDM memory usage, distinct from summed process counters.
pub fn adapter_memory() -> anyhow::Result<Vec<GpuAdapterMemory>> {
    let script = r#"$ErrorActionPreference = 'Stop'
Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory | ForEach-Object {
    if ($_.Name -ne '_Total') {
        '{0}|{1}|{2}' -f $_.Name, $_.DedicatedUsage, $_.SharedUsage
    }
}"#;
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()?;
    anyhow::ensure!(output.status.success(), "GPU adapter counters unavailable: {}", String::from_utf8_lossy(&output.stderr));
    Ok(parse_adapters(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(test)]
mod adapter_tests {
    use super::*;
    #[test]
    fn parses_distinct_adapters() {
        let rows = parse_adapters("gpu_a|100|20\ngpu_b|200|30\ninvalid");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].dedicated_bytes, 200);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NvidiaMemory {
    pub uuid: String,
    pub name: String,
    pub total_mib: u64,
    pub used_mib: u64,
    pub free_mib: u64,
}

fn parse_nvidia_memory(output: &str) -> Vec<NvidiaMemory> {
    output.lines().filter_map(|line| {
        let fields: Vec<_> = line.split(',').map(str::trim).collect();
        if fields.len() != 5 || fields[0].is_empty() { return None; }
        let total_mib: u64 = fields[2].parse().ok()?;
        let used_mib: u64 = fields[3].parse().ok()?;
        let free_mib: u64 = fields[4].parse().ok()?;
        if total_mib == 0 || used_mib > total_mib || free_mib > total_mib { return None; }
        Some(NvidiaMemory { uuid: fields[0].to_owned(), name: fields[1].to_owned(), total_mib, used_mib, free_mib })
    }).collect()
}

/// Optional NVIDIA driver telemetry. No CUDA toolkit dependency.
pub fn nvidia_memory() -> anyhow::Result<Vec<NvidiaMemory>> {
    let output = Command::new("nvidia-smi.exe")
        .args(["--query-gpu=uuid,name,memory.total,memory.used,memory.free", "--format=csv,noheader,nounits"])
        .output()?;
    anyhow::ensure!(output.status.success(), "nvidia-smi unavailable");
    let rows = parse_nvidia_memory(&String::from_utf8_lossy(&output.stdout));
    anyhow::ensure!(!rows.is_empty(), "No valid NVIDIA memory counters");
    Ok(rows)
}

#[cfg(test)]
mod nvidia_tests {
    use super::*;
    #[test]
    fn rejects_unknown_and_invalid_capacity() {
        let rows = parse_nvidia_memory("GPU-a, GTX 1650, 4096, 1024, 3072\nGPU-b, Unknown, N/A, N/A, N/A\nGPU-c, Bad, 100, 200, 0");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].free_mib, 3072);
    }
}
