//! Lightweight Docker / Podman / Distrobox container management backend.
//!
//! Automatically detects locally available OCI runtimes (`docker`, `podman`) and
//! `distrobox`, lists containers with status and exposed ports, executes lifecycle
//! actions (Start / Stop / Restart / Logs / Interactive Shell), and safely prunes
//! dangling images and build caches without touching volumes or running containers.

use std::collections::HashSet;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerRuntime {
    Docker,
    Podman,
    Distrobox,
}

impl ContainerRuntime {
    pub fn label(self) -> &'static str {
        match self {
            Self::Docker => "Docker",
            Self::Podman => "Podman",
            Self::Distrobox => "Distrobox",
        }
    }

    pub fn cli(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Distrobox => "distrobox",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInfo {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub running: bool,
    pub ports: String,
    pub runtime: ContainerRuntime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContainerInventory {
    pub available_runtimes: Vec<ContainerRuntime>,
    pub containers: Vec<ContainerInfo>,
    pub reclaimable_summary: Option<String>,
    pub error: Option<String>,
}

fn command_available(bin: &str) -> bool {
    Command::new(bin)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Parse tab-delimited `docker ps -a` / `podman ps -a` output.
pub fn parse_oci_ps_output(runtime: ContainerRuntime, stdout: &str) -> Vec<ContainerInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let id = parts[0].trim().to_string();
        let name = parts[1].trim().to_string();
        let image = parts[2].trim().to_string();
        let status = parts[3].trim().to_string();
        let ports = parts
            .get(4)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let running = status.to_ascii_lowercase().starts_with("up");
        out.push(ContainerInfo {
            id,
            name,
            image,
            status,
            running,
            ports,
            runtime,
        });
    }
    out
}

/// Parse `distrobox list --no-color` pipe-delimited table output.
pub fn parse_distrobox_list_output(stdout: &str) -> Vec<ContainerInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("ID ") || trimmed.starts_with("ID|") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('|').map(str::trim).collect();
        if cols.len() < 4 {
            continue;
        }
        let id = cols[0].to_string();
        let name = cols[1].to_string();
        let status = cols[2].to_string();
        let image = cols[3].to_string();
        if id.eq_ignore_ascii_case("ID") || name.is_empty() {
            continue;
        }
        let running = status.to_ascii_lowercase().starts_with("up");
        out.push(ContainerInfo {
            id,
            name,
            image,
            status,
            running,
            ports: String::new(),
            runtime: ContainerRuntime::Distrobox,
        });
    }
    out
}

/// Merge distrobox and OCI container lists, preferring the `Distrobox` entry when
/// the same container name appears in both.
pub fn merge_container_lists(
    distroboxes: Vec<ContainerInfo>,
    oci_containers: Vec<ContainerInfo>,
) -> Vec<ContainerInfo> {
    let dbx_names: HashSet<String> = distroboxes.iter().map(|c| c.name.clone()).collect();
    let mut merged = distroboxes;
    for c in oci_containers {
        if !dbx_names.contains(&c.name) {
            merged.push(c);
        }
    }
    merged.sort_by(|a, b| {
        b.running
            .cmp(&a.running)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    merged
}

fn probe_oci_df(runtime: ContainerRuntime) -> Option<String> {
    let out = Command::new(runtime.cli())
        .args(["system", "df", "--format", "{{.Type}}: {{.Reclaimable}}"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parts: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.ends_with(": 0B (0%)") && !l.ends_with(": 0B"))
        .map(ToOwned::to_owned)
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(format!("{} · {}", runtime.label(), parts.join(" · ")))
    }
}

/// Probe all installed container runtimes (`docker`, `podman`, `distrobox`).
pub fn probe_containers() -> ContainerInventory {
    let mut available_runtimes = Vec::new();
    let mut oci_containers = Vec::new();
    let mut distroboxes = Vec::new();
    let mut df_summaries = Vec::new();
    let mut errors = Vec::new();

    if command_available("distrobox") {
        available_runtimes.push(ContainerRuntime::Distrobox);
        if let Ok(out) = Command::new("distrobox")
            .args(["list", "--no-color"])
            .output()
            && out.status.success()
        {
            distroboxes.extend(parse_distrobox_list_output(&String::from_utf8_lossy(
                &out.stdout,
            )));
        }
    }

    for runtime in [ContainerRuntime::Docker, ContainerRuntime::Podman] {
        if !command_available(runtime.cli()) {
            continue;
        }
        available_runtimes.push(runtime);
        match Command::new(runtime.cli())
            .args([
                "ps",
                "-a",
                "--format",
                "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}",
            ])
            .output()
        {
            Ok(out) if out.status.success() => {
                oci_containers.extend(parse_oci_ps_output(
                    runtime,
                    &String::from_utf8_lossy(&out.stdout),
                ));
                if let Some(summary) = probe_oci_df(runtime) {
                    df_summaries.push(summary);
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !stderr.is_empty() {
                    errors.push(format!("{}: {}", runtime.label(), stderr));
                }
            }
            Err(err) => errors.push(format!("{}: {err}", runtime.label())),
        }
    }

    let containers = merge_container_lists(distroboxes, oci_containers);
    let reclaimable_summary = if df_summaries.is_empty() {
        None
    } else {
        Some(df_summaries.join(" | "))
    };
    let error = if errors.is_empty() {
        None
    } else {
        Some(errors.join(" ; "))
    };

    ContainerInventory {
        available_runtimes,
        containers,
        reclaimable_summary,
        error,
    }
}

/// Execute Start / Stop / Restart on a Docker, Podman, or Distrobox container.
pub fn run_container_action(
    runtime: ContainerRuntime,
    id_or_name: &str,
    action: ContainerAction,
) -> Result<String, String> {
    let target = id_or_name.trim();
    if target.is_empty() {
        return Err("Empty container identifier".to_string());
    }

    match runtime {
        ContainerRuntime::Docker | ContainerRuntime::Podman => {
            let subcmd = match action {
                ContainerAction::Start => "start",
                ContainerAction::Stop => "stop",
                ContainerAction::Restart => "restart",
            };
            let out = Command::new(runtime.cli())
                .args([subcmd, target])
                .output()
                .map_err(|e| format!("Failed to invoke {}: {e}", runtime.cli()))?;
            if out.status.success() {
                Ok(format!("{} {subcmd} {target}", runtime.label()))
            } else {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Err(if err.is_empty() {
                    format!("{} {subcmd} exited with {}", runtime.cli(), out.status)
                } else {
                    err
                })
            }
        }
        ContainerRuntime::Distrobox => match action {
            ContainerAction::Start => {
                let out = Command::new("distrobox")
                    .args(["enter", "--name", target, "--", "true"])
                    .output()
                    .map_err(|e| format!("Failed to start distrobox: {e}"))?;
                if out.status.success() {
                    Ok(format!("Distrobox started {target}"))
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            }
            ContainerAction::Stop => {
                let out = Command::new("distrobox")
                    .args(["stop", "--yes", target])
                    .output()
                    .map_err(|e| format!("Failed to stop distrobox: {e}"))?;
                if out.status.success() {
                    Ok(format!("Distrobox stopped {target}"))
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            }
            ContainerAction::Restart => {
                let _ = Command::new("distrobox")
                    .args(["stop", "--yes", target])
                    .output();
                let out = Command::new("distrobox")
                    .args(["enter", "--name", target, "--", "true"])
                    .output()
                    .map_err(|e| format!("Failed to restart distrobox: {e}"))?;
                if out.status.success() {
                    Ok(format!("Distrobox restarted {target}"))
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            }
        },
    }
}

/// Fetch recent stdout/stderr logs for a container.
pub fn fetch_container_logs(
    runtime: ContainerRuntime,
    id_or_name: &str,
    tail: usize,
) -> Result<String, String> {
    let tail_str = tail.max(20).to_string();
    let candidates: &[&str] = match runtime {
        ContainerRuntime::Docker => &["docker"],
        ContainerRuntime::Podman => &["podman"],
        ContainerRuntime::Distrobox => &["podman", "docker"],
    };
    let mut last_err = String::new();
    for cli in candidates {
        if !command_available(cli) {
            continue;
        }
        match Command::new(cli)
            .args(["logs", "--tail", &tail_str, id_or_name])
            .output()
        {
            Ok(out) if out.status.success() => {
                let mut combined = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr);
                if !stderr.trim().is_empty() {
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str(&stderr);
                }
                return Ok(if combined.trim().is_empty() {
                    "(no log output)".to_string()
                } else {
                    combined
                });
            }
            Ok(out) => {
                last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(if last_err.is_empty() {
        "Unable to fetch container logs".to_string()
    } else {
        last_err
    })
}

/// Spawn a local terminal emulator attached to the container's interactive shell.
pub fn open_container_shell(runtime: ContainerRuntime, id_or_name: &str) -> Result<String, String> {
    let shell_cmd = match runtime {
        ContainerRuntime::Distrobox => format!("distrobox enter {id_or_name}"),
        ContainerRuntime::Docker | ContainerRuntime::Podman => format!(
            "{} exec -it {id_or_name} /bin/sh -lc 'command -v bash >/dev/null 2>&1 && exec bash || exec sh'",
            runtime.cli()
        ),
    };

    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "tell application \"Terminal\" to do script \"{}\"",
            shell_cmd.replace('"', "\\\"")
        );
        Command::new("osascript")
            .args(["-e", &script])
            .spawn()
            .map_err(|e| format!("Failed to open Terminal: {e}"))?;
        Ok(format!("Opened shell for {id_or_name}"))
    }

    #[cfg(not(target_os = "macos"))]
    {
        let terminals: &[(&str, &[&str])] = &[
            ("ghostty", &["-e", "sh", "-lc"]),
            ("kitty", &["sh", "-lc"]),
            ("alacritty", &["-e", "sh", "-lc"]),
            ("wezterm", &["start", "--", "sh", "-lc"]),
            ("konsole", &["-e", "sh", "-lc"]),
            ("gnome-terminal", &["--", "sh", "-lc"]),
            ("xfce4-terminal", &["-e"]),
            ("xterm", &["-e", "sh", "-lc"]),
        ];
        for (bin, args) in terminals {
            if command_available(bin) {
                Command::new(bin)
                    .args(*args)
                    .arg(&shell_cmd)
                    .spawn()
                    .map_err(|e| format!("Failed to launch {bin}: {e}"))?;
                return Ok(format!("Opened shell in {bin} for {id_or_name}"));
            }
        }
        Err("No supported terminal emulator found (ghostty/kitty/alacritty/konsole/gnome-terminal/xterm)".to_string())
    }
}

/// Safely prune dangling images and build cache for Docker / Podman without touching
/// running containers, tagged images, or data volumes.
pub fn prune_container_cache(runtime: ContainerRuntime) -> Result<String, String> {
    let cli = match runtime {
        ContainerRuntime::Docker => "docker",
        ContainerRuntime::Podman => "podman",
        ContainerRuntime::Distrobox => {
            if command_available("podman") {
                "podman"
            } else if command_available("docker") {
                "docker"
            } else {
                return Err("Neither podman nor docker is available".to_string());
            }
        }
    };
    if !command_available(cli) {
        return Err(format!("{cli} is not installed"));
    }

    let mut notes = Vec::new();
    for args in [
        &["image", "prune", "-f"][..],
        &["builder", "prune", "-f"][..],
    ] {
        if let Ok(out) = Command::new(cli).args(args).output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(reclaimed) = text
                .lines()
                .rev()
                .find(|l| l.to_ascii_lowercase().contains("reclaimed"))
            {
                notes.push(reclaimed.trim().to_string());
            }
        }
    }

    if notes.is_empty() {
        Ok(format!("{cli}: dangling images & build cache pruned"))
    } else {
        Ok(format!("{cli}: {}", notes.join(" · ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_oci_ps_output_parses_running_and_exited_containers() {
        let sample = "a1b2c3d4\tpostgres-dev\tpostgres:16-alpine\tUp 3 hours\t0.0.0.0:5432->5432/tcp\n\
                      e5f6g7h8\tredis-cache\tredis:7\tExited (0) 2 days ago\t\n";
        let list = parse_oci_ps_output(ContainerRuntime::Docker, sample);
        assert_eq!(list.len(), 2);
        assert!(list[0].running);
        assert_eq!(list[0].name, "postgres-dev");
        assert_eq!(list[0].ports, "0.0.0.0:5432->5432/tcp");
        assert!(!list[1].running);
        assert_eq!(list[1].name, "redis-cache");
        assert_eq!(list[1].ports, "");
    }

    #[test]
    fn parse_distrobox_list_output_parses_pipe_table() {
        let sample = "ID           | NAME                 | STATUS             | IMAGE\n\
                      9f8e7d6c5b4a | arch-dev             | Up 12 minutes      | archlinux:latest\n\
                      1a2b3c4d5e6f | ubuntu-24            | Exited (0) 1 day   | ubuntu:24.04\n";
        let list = parse_distrobox_list_output(sample);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "arch-dev");
        assert!(list[0].running);
        assert_eq!(list[0].runtime, ContainerRuntime::Distrobox);
        assert_eq!(list[1].name, "ubuntu-24");
        assert!(!list[1].running);
    }

    #[test]
    fn merge_container_lists_prefers_distrobox_and_sorts_running_first() {
        let dbx = vec![ContainerInfo {
            id: "1".into(),
            name: "arch-dev".into(),
            image: "archlinux:latest".into(),
            status: "Exited".into(),
            running: false,
            ports: String::new(),
            runtime: ContainerRuntime::Distrobox,
        }];
        let oci = vec![
            ContainerInfo {
                id: "1".into(),
                name: "arch-dev".into(),
                image: "archlinux:latest".into(),
                status: "Exited".into(),
                running: false,
                ports: String::new(),
                runtime: ContainerRuntime::Podman,
            },
            ContainerInfo {
                id: "2".into(),
                name: "pg".into(),
                image: "postgres:16".into(),
                status: "Up 1 hour".into(),
                running: true,
                ports: "5432/tcp".into(),
                runtime: ContainerRuntime::Docker,
            },
        ];
        let merged = merge_container_lists(dbx, oci);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "pg");
        assert!(merged[0].running);
        assert_eq!(merged[1].name, "arch-dev");
        assert_eq!(merged[1].runtime, ContainerRuntime::Distrobox);
    }
}
