//! Read-only JSON-RPC 2.0 MCP server over stdin/stdout (`coolview --mcp`).

use std::cmp::Ordering;
use std::io::{BufRead, Write};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppResult;
use crate::hub::AppHub;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Run the read-only MCP stdio server until EOF on stdin.
pub fn run_mcp_stdio_server(hub: Arc<AppHub>) -> AppResult<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(response) = handle_mcp_request(&hub, trimmed) {
            writeln!(out, "{response}")?;
            out.flush()?;
        }
    }

    Ok(())
}

/// Handle a single JSON-RPC 2.0 request line. Returns `None` for notifications.
pub fn handle_mcp_request(hub: &AppHub, request_json: &str) -> Option<String> {
    let req: JsonRpcRequest = match serde_json::from_str(request_json) {
        Ok(parsed) => parsed,
        Err(err) => {
            return Some(error_response(
                Value::Null,
                -32700,
                &format!("Parse error: {err}"),
            ));
        }
    };

    // Notifications (no `id`) receive no response per JSON-RPC 2.0.
    if req.method == "notifications/initialized" || req.id.is_none() {
        return None;
    }

    let id = req.id.unwrap_or(Value::Null);

    let response = match req.method.as_str() {
        "initialize" => ok_response(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "coolview",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => ok_response(id, json!({})),
        "tools/list" => ok_response(id, json!({ "tools": tool_definitions() })),
        "tools/call" => handle_tools_call(hub, id, &req.params),
        unknown => error_response(id, -32601, &format!("Method not found: {unknown}")),
    };

    Some(response)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_system_overview",
            "description": "Return a read-only overview of host CPU, memory, zram, PSI pressure, GPU, disk/network throughput, battery, and uptime.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "list_top_processes",
            "description": "List the top resource-consuming processes from the latest snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of processes to return (1..=100, default 15)."
                    },
                    "sort_by": {
                        "type": "string",
                        "enum": ["cpu", "memory", "disk", "gpu"],
                        "description": "Metric to sort processes by (default 'cpu')."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "query_history_spikes",
            "description": "Query recent telemetry history for peak load spikes along with PSI metrics and top processes at each spike.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "range_secs": {
                        "type": "integer",
                        "description": "Lookback window in seconds (default 300)."
                    },
                    "metric": {
                        "type": "string",
                        "enum": ["cpu", "memory", "gpu", "disk", "network"],
                        "description": "Metric to rank spikes by (default 'cpu')."
                    },
                    "top_n": {
                        "type": "integer",
                        "description": "Number of peak samples to return (1..=50, default 5)."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "list_services",
            "description": "List system and user systemd services with optional name/description filtering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter on unit name or description."
                    },
                    "active_only": {
                        "type": "boolean",
                        "description": "When true, only return units whose active_state is 'active'."
                    }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn handle_tools_call(hub: &AppHub, id: Value, params: &Value) -> String {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_response(id, -32602, "Missing required parameter: name");
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let result = match name {
        "get_system_overview" => Ok(tool_get_system_overview(hub)),
        "list_top_processes" => Ok(tool_list_top_processes(hub, &args)),
        "query_history_spikes" => Ok(tool_query_history_spikes(hub, &args)),
        "list_services" => tool_list_services(hub, &args),
        other => return error_response(id, -32602, &format!("Unknown tool: {other}")),
    };

    match result {
        Ok(payload) => {
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
            ok_response(
                id,
                json!({
                    "content": [
                        {
                            "type": "text",
                            "text": text
                        }
                    ],
                    "isError": false
                }),
            )
        }
        Err(err_msg) => ok_response(
            id,
            json!({
                "content": [
                    {
                        "type": "text",
                        "text": err_msg
                    }
                ],
                "isError": true
            }),
        ),
    }
}

fn tool_get_system_overview(hub: &AppHub) -> Value {
    let info = hub.static_info();
    let snap = hub.latest_snapshot();

    json!({
        "host": {
            "hostname": info.hostname,
            "os_name": info.os_name,
            "kernel_version": info.kernel_version,
            "cpu_model": info.cpu_model,
            "physical_cores": info.physical_cores,
            "logical_cores": info.logical_cores,
            "display_session": info.display_session
        },
        "timestamp_ms": snap.timestamp_ms,
        "uptime_secs": snap.uptime_secs,
        "cpu": {
            "total_pct": snap.cpu.total_pct,
            "user_pct": snap.cpu.user_pct,
            "system_pct": snap.cpu.system_pct,
            "iowait_pct": snap.cpu.iowait_pct,
            "avg_freq_mhz": snap.cpu.avg_freq_mhz,
            "temp_celsius": snap.cpu.temp_celsius,
            "power_watts": snap.cpu.power_watts,
            "load_avg": snap.cpu.load_avg
        },
        "memory": {
            "used_bytes": snap.memory.used_bytes,
            "total_bytes": snap.memory.total_bytes,
            "available_bytes": snap.memory.available_bytes,
            "swap_used_bytes": snap.memory.swap_used_bytes,
            "swap_total_bytes": snap.memory.swap_total_bytes,
            "zram": snap.memory.zram
        },
        "psi": snap.psi,
        "gpus": snap.gpus,
        "disk_total_bps": snap.total_disk_bps(),
        "net_rx_bps": snap.total_net_rx_bps(),
        "net_tx_bps": snap.total_net_tx_bps(),
        "battery": snap.battery,
        "process_count": snap.processes.len()
    })
}

fn tool_list_top_processes(hub: &AppHub, args: &Value) -> Value {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, 100) as usize;
    let sort_by = args.get("sort_by").and_then(Value::as_str).unwrap_or("cpu");

    let snap = hub.latest_snapshot();
    let mut procs: Vec<_> = snap.processes.iter().collect();

    procs.sort_by(|a, b| match sort_by {
        "memory" => b.mem_private_bytes.cmp(&a.mem_private_bytes),
        "disk" => b
            .disk_read_bps
            .saturating_add(b.disk_write_bps)
            .cmp(&a.disk_read_bps.saturating_add(a.disk_write_bps)),
        "gpu" => b.gpu_pct.partial_cmp(&a.gpu_pct).unwrap_or(Ordering::Equal),
        _ => b.cpu_pct.partial_cmp(&a.cpu_pct).unwrap_or(Ordering::Equal),
    });

    let items: Vec<Value> = procs
        .into_iter()
        .take(limit)
        .map(|p| {
            json!({
                "pid": p.id.pid,
                "name": p.display_name,
                "user": p.user,
                "origin": p.origin.badge_label(),
                "cpu_pct": p.cpu_pct,
                "mem_private_bytes": p.mem_private_bytes,
                "mem_rss_bytes": p.mem_rss_bytes,
                "gpu_pct": p.gpu_pct,
                "disk_total_bps": p.disk_read_bps.saturating_add(p.disk_write_bps),
                "threads": p.threads
            })
        })
        .collect();

    json!({
        "timestamp_ms": snap.timestamp_ms,
        "sort_by": sort_by,
        "processes": items
    })
}

fn tool_query_history_spikes(hub: &AppHub, args: &Value) -> Value {
    let range_secs = args
        .get("range_secs")
        .and_then(Value::as_u64)
        .unwrap_or(300)
        .clamp(10, 86_400);
    let metric = args.get("metric").and_then(Value::as_str).unwrap_or("cpu");
    let top_n = args
        .get("top_n")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 50) as usize;

    let points = hub.history_points(range_secs);
    let mut scored: Vec<(f64, _)> = points
        .into_iter()
        .map(|pt| {
            let val = match metric {
                "memory" => {
                    if pt.mem_total_bytes == 0 {
                        0.0
                    } else {
                        (pt.mem_used_bytes as f64 / pt.mem_total_bytes as f64) * 100.0
                    }
                }
                "gpu" => pt.gpu_total_pct.unwrap_or(0.0) as f64,
                "disk" => pt.disk_total_bps as f64,
                "network" => pt.net_rx_bps.saturating_add(pt.net_tx_bps) as f64,
                _ => pt.cpu_total_pct as f64,
            };
            (val, pt)
        })
        .collect();

    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));

    let spikes: Vec<Value> = scored
        .into_iter()
        .take(top_n)
        .map(|(value, pt)| {
            json!({
                "timestamp_ms": pt.timestamp_ms,
                "metric": metric,
                "value": value,
                "psi": pt.psi,
                "top_processes": pt.top_processes
            })
        })
        .collect();

    json!({
        "range_secs": range_secs,
        "metric": metric,
        "spikes": spikes
    })
}

fn tool_list_services(hub: &AppHub, args: &Value) -> Result<Value, String> {
    let filter = args
        .get("filter")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let active_only = args
        .get("active_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let units = hub
        .list_services()
        .map_err(|err| format!("failed to list services: {err}"))?;

    let filtered: Vec<_> = units
        .into_iter()
        .filter(|u| !active_only || u.active_state == "active")
        .filter(|u| {
            filter.as_ref().is_none_or(|needle| {
                u.name.to_lowercase().contains(needle)
                    || u.description.to_lowercase().contains(needle)
            })
        })
        .collect();

    Ok(json!({
        "count": filtered.len(),
        "services": filtered
    }))
}

fn ok_response(id: Value, result: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
    .to_string()
}

fn error_response(id: Value, code: i32, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn handles_mcp_lifecycle_and_read_only_tools() {
        let hub = AppHub::start(true).expect("mock hub should start");

        // 1. initialize
        let init_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        )
        .expect("initialize returns a response");
        let init_val: Value = serde_json::from_str(&init_resp).expect("valid json");
        assert_eq!(init_val["id"], 1);
        assert_eq!(init_val["result"]["serverInfo"]["name"], "coolview");

        // 2. notifications/initialized produces no response
        assert!(
            handle_mcp_request(
                &hub,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );

        // 3. tools/list returns all 4 read-only tools
        let list_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        )
        .expect("tools/list returns a response");
        let list_val: Value = serde_json::from_str(&list_resp).expect("valid json");
        let tools = list_val["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 4);

        // 4. tools/call -> get_system_overview
        let overview_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_system_overview","arguments":{}}}"#,
        )
        .expect("overview returns a response");
        let overview_val: Value = serde_json::from_str(&overview_resp).expect("valid json");
        assert_eq!(overview_val["result"]["isError"], false);

        // 5. tools/call -> list_top_processes
        let procs_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_top_processes","arguments":{"limit":5,"sort_by":"cpu"}}}"#,
        )
        .expect("top processes returns a response");
        let procs_val: Value = serde_json::from_str(&procs_resp).expect("valid json");
        assert_eq!(procs_val["result"]["isError"], false);

        // 6. tools/call -> query_history_spikes
        let spikes_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"query_history_spikes","arguments":{"range_secs":60,"metric":"cpu","top_n":3}}}"#,
        )
        .expect("history spikes returns a response");
        let spikes_val: Value = serde_json::from_str(&spikes_resp).expect("valid json");
        assert_eq!(spikes_val["result"]["isError"], false);

        // 7. tools/call -> list_services
        let svc_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"list_services","arguments":{"active_only":false}}}"#,
        )
        .expect("list services returns a response");
        let svc_val: Value = serde_json::from_str(&svc_resp).expect("valid json");
        assert_eq!(svc_val["result"]["isError"], false);

        // 8. Unknown method returns JSON-RPC -32601
        let err_resp = handle_mcp_request(
            &hub,
            r#"{"jsonrpc":"2.0","id":7,"method":"unknown/method","params":{}}"#,
        )
        .expect("error response");
        let err_val: Value = serde_json::from_str(&err_resp).expect("valid json");
        assert_eq!(err_val["error"]["code"], -32601);
    }
}
