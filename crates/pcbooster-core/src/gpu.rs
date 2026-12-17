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
