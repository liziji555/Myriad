//! 跨平台、零 `unsafe` 插件进程树资源监控（内存 RSS 与子进程数，框架总纲 第 5.7 节 / `[limits]`）。

/// 单个插件进程树的瞬时资源用量采样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessTreeUsage {
    /// 整棵进程树常驻内存总计（字节）。
    pub rss_bytes: u64,
    /// 整棵进程树内的存活进程总数（含主进程及其派生的子进程）。
    pub process_count: u32,
}

/// 采集指定根 PID 所属插件进程树的内存占用与进程总数。
///
/// - Linux：直接扫描 `/proc` 匹配同一进程组（`sa_tools::process::Tree` 使用 `ProcessGroup::leader()`），
///   零子进程开销且毫秒级；
/// - Windows：通过内置 `tasklist` 读取主进程内存，若需统计子进程数则补充查询 Win32_Process 进程树；
/// - 其他 Unix（macOS 等）：通过 `ps` 按进程组汇总。
pub fn measure_process_tree(root_pid: u32, count_children: bool) -> Option<ProcessTreeUsage> {
    #[cfg(target_os = "linux")]
    {
        let _ = count_children;
        measure_linux_proc_group(root_pid)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = count_children;
        measure_unix_ps_group(root_pid)
    }
    #[cfg(windows)]
    {
        measure_windows_process(root_pid, count_children)
    }
}

#[cfg(target_os = "linux")]
fn measure_linux_proc_group(root_pid: u32) -> Option<ProcessTreeUsage> {
    let root_stat = std::fs::read_to_string(format!("/proc/{root_pid}/stat")).ok()?;
    let target_pgid = parse_linux_stat_pgid(&root_stat).unwrap_or(root_pid);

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
        if parse_linux_stat_pgid(&stat) != Some(target_pgid) {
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
fn measure_unix_ps_group(root_pid: u32) -> Option<ProcessTreeUsage> {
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
        if pg_s.parse::<u32>().ok() == Some(root_pid) {
            count = count.saturating_add(1);
            if let Ok(kb) = rss_s.parse::<u64>() {
                total_rss_bytes = total_rss_bytes.saturating_add(kb.saturating_mul(1024));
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

#[cfg(windows)]
fn measure_windows_process(root_pid: u32, count_children: bool) -> Option<ProcessTreeUsage> {
    if count_children {
        // 统计 root_pid 及其所有后代进程的 WorkingSetSize 与进程数
        let script = format!(
            "$all = Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,WorkingSetSize; \
             $seen = @{{ {root_pid} = $true }}; $changed = $true; \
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
    }

    let out = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH", "/FI", &format!("PID eq {root_pid}")])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout.lines().find(|l| l.contains(&root_pid.to_string()))?;
    // CSV 格式："image.exe","1234","Console","1","12,345 K"
    let mem_col = line.rsplit(',').next()?.trim().trim_matches('"');
    let digits: String = mem_col.chars().filter(|c| c.is_ascii_digit()).collect();
    let kb = digits.parse::<u64>().ok()?;
    Some(ProcessTreeUsage {
        rss_bytes: kb.saturating_mul(1024),
        process_count: 1,
    })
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
    fn measures_current_process_usage() {
        let pid = std::process::id();
        let usage = measure_process_tree(pid, false).expect("current process should be measurable");
        assert!(usage.process_count >= 1);
        assert!(usage.rss_bytes > 0);
    }
}
