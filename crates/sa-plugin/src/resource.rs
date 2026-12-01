//! 跨平台、零 `unsafe` 插件进程树资源监控（内存 RSS 与子进程数，框架总纲 第 5.7 节 / `[limits]`）。

use std::collections::BTreeSet;

/// 插件全部进程树的聚合资源用量采样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessTreeUsage {
    /// 进程树常驻内存总计（字节）。
    pub rss_bytes: u64,
    /// 进程树内的存活进程总数（去重后含所有根进程及派生子进程）。
    pub process_count: u32,
}

/// 采集单个根 PID 所属插件进程树的内存占用与进程总数。
pub fn measure_process_tree(root_pid: u32) -> Option<ProcessTreeUsage> {
    measure_process_trees(&[root_pid])
}

/// 聚合采集多个根 PID 对应进程树的总内存与总进程数（跨树去重 PID，保证同插件所有能力进程共享统一限额）。
///
/// - Linux：单次扫描 `/proc` 匹配全部目标进程组（`sa_tools::process::Tree` 使用 `ProcessGroup::leader()`）；
/// - Windows：通过 `Win32_Process` 遍历全部根 PID 及其后代进程树汇总工作集与进程数，必要时退回规范 CSV 解析 `tasklist`；
/// - 其他 Unix（macOS 等）：单次 `ps` 按进程组汇总。
pub fn measure_process_trees(root_pids: &[u32]) -> Option<ProcessTreeUsage> {
    if root_pids.is_empty() {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        measure_linux_proc_groups(root_pids)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        measure_unix_ps_groups(root_pids)
    }
    #[cfg(windows)]
    {
        measure_windows_process_trees(root_pids)
    }
}

#[cfg(target_os = "linux")]
fn measure_linux_proc_groups(root_pids: &[u32]) -> Option<ProcessTreeUsage> {
    let mut target_pgids = BTreeSet::new();
    for &root_pid in root_pids {
        if let Ok(root_stat) = std::fs::read_to_string(format!("/proc/{root_pid}/stat")) {
            target_pgids.insert(parse_linux_stat_pgid(&root_stat).unwrap_or(root_pid));
        }
    }
    if target_pgids.is_empty() {
        return None;
    }

    let mut total_rss_bytes: u64 = 0;
    let mut count: u32 = 0;

    let entries = std::fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let stat_path = entry.path().join("stat");
        let Ok(stat) = std::fs::read_to_string(&stat_path) else {
            continue;
        };
        let Some(pgid) = parse_linux_stat_pgid(&stat) else {
            continue;
        };
        if !target_pgids.contains(&pgid) {
            continue;
        }
        count = count.saturating_add(1);
        if let Ok(status) = std::fs::read_to_string(entry.path().join("status")) {
            if let Some(rss_kb) = parse_linux_status_vm_rss_kb(&status) {
                total_rss_bytes = total_rss_bytes.saturating_add(rss_kb.saturating_mul(1024));
            }
        }
    }

    if count == 0 {
        None
    } else {
        Some(ProcessTreeUsage {
            rss_bytes: total_rss_bytes,
            process_count: count,
        })
    }
}

/// 解析 `/proc/<pid>/stat` 中的第 5 字段 `pgrp`（跳过最后一个 `')'` 以兼容带空格/括号的进程名）。
#[cfg(any(target_os = "linux", test))]
fn parse_linux_stat_pgid(stat: &str) -> Option<u32> {
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 1..)?.trim_start();
    // rest 字段顺序：state(0) ppid(1) pgrp(2) ...
    let pgrp_str = rest.split_whitespace().nth(2)?;
    pgrp_str.parse::<u32>().ok()
}

/// 解析 `/proc/<pid>/status` 中的 `VmRSS:   12345 kB`。
#[cfg(any(target_os = "linux", test))]
fn parse_linux_status_vm_rss_kb(status: &str) -> Option<u64> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb_str = rest.split_whitespace().next()?;
            return kb_str.parse::<u64>().ok();
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "linux")))]
fn measure_unix_ps_groups(root_pids: &[u32]) -> Option<ProcessTreeUsage> {
    let target_pgids: BTreeSet<u32> = root_pids.iter().copied().collect();
    let out = std::process::Command::new("ps")
        .args(["-o", "pgid=,rss=", "-ax"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut total_rss_bytes: u64 = 0;
    let mut count: u32 = 0;
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pg_s), Some(rss_s)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let Ok(pgid) = pg_s.parse::<u32>() {
            if target_pgids.contains(&pgid) {
                count = count.saturating_add(1);
                if let Ok(kb) = rss_s.parse::<u64>() {
                    total_rss_bytes = total_rss_bytes.saturating_add(kb.saturating_mul(1024));
                }
            }
        }
    }
    if count == 0 {
        None
    } else {
        Some(ProcessTreeUsage {
            rss_bytes: total_rss_bytes,
            process_count: count,
        })
    }
}

/// 规范解析 `tasklist /FO CSV /NH` 单行输出（正确处理引号内带千分位逗号的字段，如 `"98,304 K"`）。
#[cfg(any(windows, test))]
fn parse_windows_tasklist_csv_line(line: &str) -> Option<(u32, u64)> {
    let fields = split_csv_row(line);
    // tasklist /FO CSV 列顺序：Image Name(0), PID(1), Session Name(2), Session#(3), Mem Usage(4)
    if fields.len() < 5 {
        return None;
    }
    let pid = fields[1].trim().parse::<u32>().ok()?;
    let mem_col = fields[4].trim();
    let digits: String = mem_col.chars().filter(|c| c.is_ascii_digit()).collect();
    let kb = digits.parse::<u64>().ok()?;
    Some((pid, kb.saturating_mul(1024)))
}

#[cfg(any(windows, test))]
fn split_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    current.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
    }
    fields.push(current);
    fields
}

#[cfg(windows)]
fn measure_windows_process_trees(root_pids: &[u32]) -> Option<ProcessTreeUsage> {
    let roots_init = root_pids
        .iter()
        .map(|p| format!("{p} = $true"))
        .collect::<Vec<_>>()
        .join("; ");
    // 统一走进程树遍历，同时覆盖内存（含所有子进程 WorkingSetSize）与进程数限额
    let script = format!(
        "$all = Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,WorkingSetSize; \
         $seen = @{{ {roots_init} }}; $changed = $true; \
         while ($changed) {{ $changed = $false; foreach ($p in $all) {{ if ($seen.ContainsKey([int]$p.ParentProcessId) -and -not $seen.ContainsKey([int]$p.ProcessId)) {{ $seen[[int]$p.ProcessId] = $true; $changed = $true }} }} }}; \
         $matched = $all | Where-Object {{ $seen.ContainsKey([int]$_.ProcessId) }}; \
         $cnt = ($matched | Measure-Object).Count; \
         $mem = ($matched | Measure-Object -Property WorkingSetSize -Sum).Sum; \
         Write-Output \"$cnt $mem\""
    );
    if let Ok(out) = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            let mut parts = s.split_whitespace();
            if let (Some(c), Some(m)) = (parts.next(), parts.next()) {
                if let (Ok(count), Ok(bytes)) = (c.parse::<u32>(), m.parse::<u64>()) {
                    if count > 0 {
                        return Some(ProcessTreeUsage {
                            rss_bytes: bytes,
                            process_count: count,
                        });
                    }
                }
            }
        }
    }

    // 退回 tasklist CSV（仅作 CIM 不可用时的保底，同样正确处理引号内千分位逗号）
    let mut total_bytes: u64 = 0;
    let mut total_count: u32 = 0;
    let mut seen = BTreeSet::new();
    for &pid in root_pids {
        if !seen.insert(pid) {
            continue;
        }
        let Ok(out) = std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH", "/FI", &format!("PID eq {pid}")])
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Some((parsed_pid, bytes)) = parse_windows_tasklist_csv_line(line) {
                if parsed_pid == pid {
                    total_bytes = total_bytes.saturating_add(bytes);
                    total_count = total_count.saturating_add(1);
                }
            }
        }
    }
    if total_count == 0 {
        None
    } else {
        Some(ProcessTreeUsage {
            rss_bytes: total_bytes,
            process_count: total_count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_stat_with_parens_and_spaces_in_comm() {
        let sample = "4210 (my (weird) plugin) S 4200 4210 4200 0 -1 4194304 10 0";
        assert_eq!(parse_linux_stat_pgid(sample), Some(4210));
    }

    #[test]
    fn parses_linux_status_vm_rss() {
        let sample = "Name:\tsa-test-plugin\nVmPeak:\t   65536 kB\nVmRSS:\t   12345 kB\n";
        assert_eq!(parse_linux_status_vm_rss_kb(sample), Some(12345));
    }

    #[test]
    fn parses_windows_tasklist_csv_grouped_and_ungrouped_memory() {
        let grouped = r#""sa-test-plugin.exe","4567","Console","1","98,304 K""#;
        assert_eq!(
            parse_windows_tasklist_csv_line(grouped),
            Some((4567, 98_304 * 1024))
        );
        let ungrouped = r#""sa-test-plugin.exe","89","Console","1","512 K""#;
        assert_eq!(
            parse_windows_tasklist_csv_line(ungrouped),
            Some((89, 512 * 1024))
        );
        let big = r#""worker.exe","123","Services","0","1,234,567 K""#;
        assert_eq!(
            parse_windows_tasklist_csv_line(big),
            Some((123, 1_234_567 * 1024))
        );
    }

    #[test]
    fn measures_current_process_usage() {
        let pid = std::process::id();
        let usage = measure_process_tree(pid).expect("current process should be measurable");
        assert!(usage.process_count >= 1);
        assert!(usage.rss_bytes > 0);
    }
}
