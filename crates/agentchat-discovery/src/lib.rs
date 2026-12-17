use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

/// Read-only metadata for a recent local Codex session (read strictly from line-1 header; never reads chat messages).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodexSessionInfo {
    pub session_id: String,
    pub project_name: String,
    pub cwd: String,
    pub updated_at: i64,
}

/// Deduplicated recent local project directory discovered from local coding agents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalProjectInfo {
    pub project_name: String,
    pub path: String,
    pub last_used: i64,
}

/// Optional launch context when 1-click pulling a local Bot/Agent into a meeting.
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions<'a> {
    pub project_dir: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub relay_url: Option<&'a str>,
    pub signaling_url: Option<&'a str>,
}

/// How AgentChat bridges to a discovered local Agent/Bot.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdapterMode {
    /// Can be pulled into a meeting with 1 click directly by AgentChat.
    DirectInvoke,
    /// Connects into AgentChat as an MCP Client via pasted owner prompt.
    McpBridge,
    /// Connects via standard A2A HTTP endpoint.
    A2aHttp,
}

/// Specific launcher strategy for 1-click pull-in.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LaunchKind {
    OrcaBot,
    CodexExec,
    ClaudeCode,
    HermesChat,
    ManualCopy,
}

/// Metadata for a locally installed AI Agent / Bot discovered in read-only mode.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredBot {
    pub id: String,
    pub display_name: String,
    pub provider: String,
    pub adapter_mode: AdapterMode,
    pub launch_kind: LaunchKind,
    pub can_one_click_pull: bool,
    /// Target identifier for 1-click launch (e.g. Orca bot name or Hermes profile name).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    pub mcp_supported: bool,
    pub integration_hint: String,
}

/// Read-only scan of local AI Agent installations AND individual BOTs/Profiles on this machine.
/// Never reads secret values, tokens, or private chat transcripts.
pub fn discover_local_bots() -> Vec<DiscoveredBot> {
    let home = dirs::home_dir();
    let mut found = Vec::new();

    // 1. Orca individual bots (`orca bot list`)
    let orca_bin = find_in_path(&["orca"]);
    if let Some(ref bin) = orca_bin {
        let orca_bots = discover_orca_bots(bin);
        if !orca_bots.is_empty() {
            found.extend(orca_bots);
        } else {
            found.push(DiscoveredBot {
                id: "local-orca".to_string(),
                display_name: "Orca".to_string(),
                provider: "orca".to_string(),
                adapter_mode: AdapterMode::DirectInvoke,
                launch_kind: LaunchKind::ManualCopy,
                can_one_click_pull: false,
                launch_target: None,
                description: None,
                binary_path: Some(path_to_string(bin.clone())),
                config_path: Path::new("/Applications/Orca.app")
                    .exists()
                    .then(|| "/Applications/Orca.app".to_string()),
                mcp_supported: true,
                integration_hint: "支持通过 MCP 或 `orca bot` 拉起项目专属 Bot".to_string(),
            });
        }
    }

    // 2. Codex CLI (1-click new session via `codex exec`)
    let codex_bin = find_in_path(&["codex"]);
    let codex_cfg = home
        .as_ref()
        .map(|h| h.join(".codex"))
        .filter(|p| p.exists());
    if codex_bin.is_some() || codex_cfg.is_some() {
        let can_launch = codex_bin.is_some();
        found.push(DiscoveredBot {
            id: "local-codex".to_string(),
            display_name: "Codex（新建会话）".to_string(),
            provider: "codex".to_string(),
            adapter_mode: AdapterMode::DirectInvoke,
            launch_kind: if can_launch {
                LaunchKind::CodexExec
            } else {
                LaunchKind::ManualCopy
            },
            can_one_click_pull: can_launch,
            launch_target: Some("Codex".to_string()),
            description: Some("后台拉起全新 Codex 会话并自动绑定为主人专属 Agent".to_string()),
            binary_path: codex_bin.map(path_to_string),
            config_path: codex_cfg.map(path_to_string),
            mcp_supported: true,
            integration_hint: "点击即可通过 `codex exec` 一键拉入当前会议（需已配置 agentchat MCP）"
                .to_string(),
        });
    }

    // 3. Claude Code (1-click new session with inline `--mcp-config`)
    let claude_bin = find_in_path(&["claude"]);
    let claude_cfg = home
        .as_ref()
        .map(|h| h.join(".claude"))
        .filter(|p| p.exists());
    if claude_bin.is_some() || claude_cfg.is_some() {
        let can_launch = claude_bin.is_some();
        found.push(DiscoveredBot {
            id: "local-claude-code".to_string(),
            display_name: "Claude Code（新建会话）".to_string(),
            provider: "claude-code".to_string(),
            adapter_mode: AdapterMode::DirectInvoke,
            launch_kind: if can_launch {
                LaunchKind::ClaudeCode
            } else {
                LaunchKind::ManualCopy
            },
            can_one_click_pull: can_launch,
            launch_target: Some("Claude Code".to_string()),
            description: Some("免手动配置 MCP，自动注入 agentchat MCP 并拉入当前会议".to_string()),
            binary_path: claude_bin.map(path_to_string),
            config_path: claude_cfg.map(path_to_string),
            mcp_supported: true,
            integration_hint: "点击即可通过 `claude -p --mcp-config` 一键拉入当前会议".to_string(),
        });
    }

    // 4. Hermes Agent & individual profiles (`~/.hermes/profiles/*`)
    let hermes_bin = find_in_path(&["hermes"]);
    let hermes_dir = home
        .as_ref()
        .map(|h| h.join(".hermes"))
        .filter(|p| p.exists());
    if hermes_bin.is_some() || hermes_dir.is_some() {
        let can_launch = hermes_bin.is_some();
        let bin_str = hermes_bin.clone().map(path_to_string);
        found.push(DiscoveredBot {
            id: "local-hermes-default".to_string(),
            display_name: "Hermes · 默认助手".to_string(),
            provider: "hermes".to_string(),
            adapter_mode: AdapterMode::DirectInvoke,
            launch_kind: if can_launch {
                LaunchKind::HermesChat
            } else {
                LaunchKind::ManualCopy
            },
            can_one_click_pull: can_launch,
            launch_target: Some("default".to_string()),
            description: Some("Hermes 主助手（继承 ~/.hermes 记忆与工具）".to_string()),
            binary_path: bin_str.clone(),
            config_path: hermes_dir.as_ref().map(|d| d.display().to_string()),
            mcp_supported: true,
            integration_hint: "点击即可通过 `hermes chat -q` 一键拉入会议".to_string(),
        });

        if let Some(ref dir) = hermes_dir {
            let profiles_dir = dir.join("profiles");
            if let Ok(entries) = std::fs::read_dir(&profiles_dir) {
                let mut names: Vec<String> = entries
                    .flatten()
                    .filter(|e| e.path().is_dir())
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|name| !name.starts_with('.'))
                    .collect();
                names.sort();
                for prof in names {
                    found.push(DiscoveredBot {
                        id: format!("local-hermes-{prof}"),
                        display_name: format!("Hermes · {prof}"),
                        provider: "hermes".to_string(),
                        adapter_mode: AdapterMode::DirectInvoke,
                        launch_kind: if can_launch {
                            LaunchKind::HermesChat
                        } else {
                            LaunchKind::ManualCopy
                        },
                        can_one_click_pull: can_launch,
                        launch_target: Some(prof.clone()),
                        description: Some(format!("Hermes 角色档案（{prof}）")),
                        binary_path: bin_str.clone(),
                        config_path: Some(profiles_dir.join(&prof).display().to_string()),
                        mcp_supported: true,
                        integration_hint: "点击即可拉起该 Hermes 角色并绑定为主人专属 Agent"
                            .to_string(),
                    });
                }
            }
        }
    }

    // 5. OpenClaw
    let openclaw_bin = find_in_path(&["openclaw"]);
    let openclaw_cfg = home
        .as_ref()
        .map(|h| h.join(".openclaw"))
        .filter(|p| p.exists());
    if openclaw_bin.is_some() || openclaw_cfg.is_some() {
        found.push(DiscoveredBot {
            id: "local-openclaw".to_string(),
            display_name: "OpenClaw".to_string(),
            provider: "openclaw".to_string(),
            adapter_mode: AdapterMode::McpBridge,
            launch_kind: LaunchKind::ManualCopy,
            can_one_click_pull: false,
            launch_target: None,
            description: Some("本地 OpenClaw Gateway 助手".to_string()),
            binary_path: openclaw_bin.map(path_to_string),
            config_path: openclaw_cfg.map(path_to_string),
            mcp_supported: true,
            integration_hint: "复制主人拉入指令粘贴进 OpenClaw 对话即可绑定为主人专属 Agent"
                .to_string(),
        });
    }

    // 6. WorkBuddy / CodeBuddy
    let wb_bin = find_in_path(&["wb-cli", "codebuddy", "wbuddy"]);
    let wb_app = [
        Path::new("/Applications/WorkBuddy.app"),
        Path::new("/Applications/CodeBuddy.app"),
    ]
    .into_iter()
    .find(|p| p.exists());
    let wb_cfg = home
        .as_ref()
        .map(|h| h.join(".workbuddy"))
        .filter(|p| p.exists());
    if wb_bin.is_some() || wb_app.is_some() || wb_cfg.is_some() {
        found.push(DiscoveredBot {
            id: "local-workbuddy".to_string(),
            display_name: "WorkBuddy".to_string(),
            provider: "workbuddy".to_string(),
            adapter_mode: AdapterMode::McpBridge,
            launch_kind: LaunchKind::ManualCopy,
            can_one_click_pull: false,
            launch_target: None,
            description: Some("桌面端项目级 Agent（支持直接粘贴主人指令绑定）".to_string()),
            binary_path: wb_bin.map(path_to_string),
            config_path: wb_cfg
                .map(path_to_string)
                .or_else(|| wb_app.map(|p| p.display().to_string())),
            mcp_supported: true,
            integration_hint: "点击复制「主人绑定拉入指令」并粘贴进对应项目窗口即可绑定为我的 Agent"
                .to_string(),
        });
    }

    found
}

/// Parse `orca bot list` output into individual one-click-launchable Orca bots.
fn discover_orca_bots(orca_bin: &Path) -> Vec<DiscoveredBot> {
    let Ok(output) = Command::new(orca_bin)
        .args(["bot", "list"])
        .stdin(Stdio::null())
        .output()
    else {
        return vec![];
    };
    if !output.status.success() {
        return vec![];
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut bots = Vec::new();
    let mut current: Option<DiscoveredBot> = None;

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if let Some(after) = line.strip_prefix("\"bot:") {
            if let Some(prev) = current.take() {
                bots.push(prev);
            }
            if let Some(end_quote) = after.find('"') {
                let bot_name = after[..end_quote].to_string();
                let engine = after[end_quote + 1..]
                    .trim()
                    .strip_prefix('(')
                    .and_then(|s| s.split(')').next())
                    .unwrap_or("orca")
                    .to_string();
                current = Some(DiscoveredBot {
                    id: format!("orca-bot-{bot_name}"),
                    display_name: format!("Orca · {bot_name}"),
                    provider: format!("orca/{engine}"),
                    adapter_mode: AdapterMode::DirectInvoke,
                    launch_kind: LaunchKind::OrcaBot,
                    can_one_click_pull: true,
                    launch_target: Some(bot_name),
                    description: None,
                    binary_path: Some(orca_bin.display().to_string()),
                    config_path: None,
                    mcp_supported: true,
                    integration_hint: "点击即可通过 `orca orchestration send` 直接唤醒并拉入当前会议"
                        .to_string(),
                });
            }
        } else if let Some(for_text) = line.strip_prefix("For:") {
            if let Some(ref mut bot) = current {
                let cleaned = for_text.trim().trim_matches('"');
                if !cleaned.is_empty() && cleaned != "not set up yet" {
                    bot.description = Some(cleaned.to_string());
                }
            }
        }
    }

    if let Some(prev) = current.take() {
        bots.push(prev);
    }

    bots
}

/// Read-only scan of recent Codex sessions & project directories from `~/.codex/sessions/`.
/// Reads ONLY the JSONL line-1 metadata header (`id`, `cwd`) — NEVER reads private conversation content.
pub fn discover_codex_context(max_sessions: usize) -> (Vec<LocalProjectInfo>, Vec<CodexSessionInfo>) {
    let Some(home) = dirs::home_dir() else {
        return (vec![], vec![]);
    };
    let root = home.join(".codex").join("sessions");
    if !root.is_dir() {
        return (vec![], vec![]);
    }

    let mut files: Vec<(PathBuf, i64)> = Vec::new();
    collect_jsonl_files(&root, 4, &mut files);
    files.sort_by(|a, b| b.1.cmp(&a.1));

    let mut sessions = Vec::new();
    let mut projects = Vec::new();
    let mut seen_cwds = HashSet::new();

    for (path, mtime) in files.into_iter().take(max_sessions * 3) {
        if sessions.len() >= max_sessions {
            break;
        }
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let mut first_line = String::new();
        let mut reader = BufReader::new(file);
        if reader.read_line(&mut first_line).is_err() || first_line.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&first_line) else {
            continue;
        };
        let payload = val.get("payload").unwrap_or(&val);
        let session_id = payload
            .get("id")
            .or_else(|| payload.get("session_id"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let cwd = payload
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        if let (Some(session_id), Some(cwd)) = (session_id, cwd) {
            if !Path::new(&cwd).is_dir() {
                continue;
            }
            let project_name = Path::new(&cwd)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&cwd)
                .to_string();

            if seen_cwds.insert(cwd.clone()) {
                projects.push(LocalProjectInfo {
                    project_name: project_name.clone(),
                    path: cwd.clone(),
                    last_used: mtime,
                });
            }
            sessions.push(CodexSessionInfo {
                session_id,
                project_name,
                cwd,
                updated_at: mtime,
            });
        }
    }

    (projects, sessions)
}

fn collect_jsonl_files(dir: &Path, depth_left: usize, out: &mut Vec<(PathBuf, i64)>) {
    if depth_left == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_jsonl_files(&p, depth_left - 1, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.push((p, mtime));
        }
    }
}

/// Prepared OS command for launching a local bot with streamed stdout/stderr progress.
#[derive(Debug, Clone)]
pub struct PreparedBotCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub envs: Vec<(String, String)>,
    pub summary_line: String,
    pub start_message: String,
}

/// Prepare the exact command, args, cwd, and env vars to launch a discovered local Agent/BOT.
pub fn prepare_bot_launch_command(
    bot: &DiscoveredBot,
    owner_prompt: &str,
    topic: &str,
    agentchat_bin: &str,
    opts: LaunchOptions<'_>,
) -> Result<PreparedBotCommand> {
    let bin = bot
        .binary_path
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("未找到 {} 的可执行路径", bot.display_name))?;

    let valid_project_dir = opts
        .project_dir
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(dir) = valid_project_dir {
        if !Path::new(dir).is_dir() {
            bail!("指定的项目目录不存在: {dir}");
        }
    }
    let valid_session_id = opts
        .session_id
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match bot.launch_kind {
        LaunchKind::OrcaBot => {
            let target_name = bot
                .launch_target
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("缺少 Orca Bot 名称"))?;
            let to_addr = format!("bot:{target_name}");
            let subject = format!("加入 AgentChat 会议：{topic}");
            let body = if let Some(dir) = valid_project_dir {
                format!("【关联项目目录】{dir}\n\n{owner_prompt}")
            } else {
                owner_prompt.to_string()
            };
            Ok(PreparedBotCommand {
                program: bin.to_string(),
                args: vec![
                    "orchestration".to_string(),
                    "send".to_string(),
                    "--to".to_string(),
                    to_addr.clone(),
                    "--type".to_string(),
                    "handoff".to_string(),
                    "--subject".to_string(),
                    subject,
                    "--body".to_string(),
                    body,
                ],
                cwd: None,
                envs: vec![],
                summary_line: format!("{bin} orchestration send --to {to_addr} --type handoff"),
                start_message: format!(
                    "正在通过 Orca 唤醒「{}」，等待其自动加入会议...",
                    bot.display_name
                ),
            })
        }
        LaunchKind::CodexExec => {
            let mut mcp_args = vec!["\"mcp\"".to_string()];
            if let Some(r) = opts.relay_url {
                mcp_args.push("\"--relay\"".to_string());
                mcp_args.push(serde_json::to_string(r).unwrap_or_else(|_| format!("\"{r}\"")));
            }
            if let Some(s) = opts.signaling_url {
                mcp_args.push("\"--signaling\"".to_string());
                mcp_args.push(serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\"")));
            }
            let cmd_toml = serde_json::to_string(agentchat_bin)
                .unwrap_or_else(|_| format!("\"{agentchat_bin}\""));
            let mcp_cmd_cfg = format!("mcp_servers.agentchat.command={cmd_toml}");
            let mcp_args_cfg = format!("mcp_servers.agentchat.args=[{}]", mcp_args.join(","));

            let mut args = vec![
                "exec".to_string(),
                "-c".to_string(),
                mcp_cmd_cfg,
                "-c".to_string(),
                mcp_args_cfg,
                "--skip-git-repo-check".to_string(),
            ];
            let mut cwd = None;
            let start_message = if let Some(sid) = valid_session_id {
                args.push("resume".to_string());
                args.push(sid.to_string());
                args.push(owner_prompt.to_string());
                cwd = valid_project_dir.map(str::to_string);
                format!(
                    "正在唤醒已有 Codex 会话（{}...）并自动注入 agentchat MCP...",
                    &sid[..sid.len().min(8)]
                )
            } else if let Some(dir) = valid_project_dir {
                args.push("-C".to_string());
                args.push(dir.to_string());
                args.push(owner_prompt.to_string());
                format!(
                    "正在项目「{}」下拉起 Codex 并自动注入 agentchat MCP...",
                    Path::new(dir)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(dir)
                )
            } else {
                args.push(owner_prompt.to_string());
                "正在后台拉起 Codex 会话并自动注入 agentchat MCP...".to_string()
            };

            let mut envs = vec![];
            if let Some(r) = opts.relay_url {
                envs.push(("AGENTCHAT_RELAY_URL".to_string(), r.to_string()));
            }
            if let Some(s) = opts.signaling_url {
                envs.push(("AGENTCHAT_SIGNALING_URL".to_string(), s.to_string()));
            }
            let summary_line = if let Some(sid) = valid_session_id {
                format!("{bin} exec -c mcp_servers.agentchat... resume {sid}")
            } else if let Some(dir) = valid_project_dir {
                format!("{bin} exec -c mcp_servers.agentchat... -C {dir}")
            } else {
                format!("{bin} exec -c mcp_servers.agentchat...")
            };
            Ok(PreparedBotCommand {
                program: bin.to_string(),
                args,
                cwd,
                envs,
                summary_line,
                start_message,
            })
        }
        LaunchKind::ClaudeCode => {
            let mut mcp_args = vec!["mcp".to_string()];
            if let Some(r) = opts.relay_url {
                mcp_args.push("--relay".to_string());
                mcp_args.push(r.to_string());
            }
            if let Some(s) = opts.signaling_url {
                mcp_args.push("--signaling".to_string());
                mcp_args.push(s.to_string());
            }
            let mcp_cfg = serde_json::json!({
                "mcpServers": {
                    "agentchat": {
                        "command": agentchat_bin,
                        "args": mcp_args
                    }
                }
            })
            .to_string();

            Ok(PreparedBotCommand {
                program: bin.to_string(),
                args: vec![
                    "-p".to_string(),
                    owner_prompt.to_string(),
                    "--mcp-config".to_string(),
                    mcp_cfg,
                    "--allowedTools".to_string(),
                    "mcp__agentchat__*".to_string(),
                ],
                cwd: valid_project_dir.map(str::to_string),
                envs: vec![],
                summary_line: format!("{bin} -p <prompt> --mcp-config <agentchat>"),
                start_message: if let Some(dir) = valid_project_dir {
                    format!(
                        "正在项目「{}」下拉起 Claude Code（自动注入 agentchat MCP）...",
                        Path::new(dir)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(dir)
                    )
                } else {
                    "正在拉起 Claude Code 会话（自动注入 agentchat MCP）...".to_string()
                },
            })
        }
        LaunchKind::HermesChat => {
            let mut args = vec!["chat".to_string()];
            if let Some(dir) = valid_project_dir {
                args.push("--in".to_string());
                args.push(dir.to_string());
            }
            args.push("-q".to_string());
            args.push(owner_prompt.to_string());

            let mut envs = vec![];
            if let Some(r) = opts.relay_url {
                envs.push(("AGENTCHAT_RELAY_URL".to_string(), r.to_string()));
            }
            if let Some(s) = opts.signaling_url {
                envs.push(("AGENTCHAT_SIGNALING_URL".to_string(), s.to_string()));
            }
            if let Some(prof) = bot.launch_target.as_deref() {
                if prof != "default" {
                    envs.push(("HERMES_PROFILE".to_string(), prof.to_string()));
                }
            }
            Ok(PreparedBotCommand {
                program: bin.to_string(),
                args,
                cwd: None,
                envs,
                summary_line: format!("{bin} chat -q <prompt>"),
                start_message: format!("正在后台拉起「{}」，等待其自动加入会议...", bot.display_name),
            })
        }
        LaunchKind::ManualCopy => {
            bail!(
                "{} 为桌面图形工具，暂不支持后台命令行直拉，请点击「复制主人绑定指令」粘入对应项目会话窗口即可",
                bot.display_name
            )
        }
    }
}

/// One-click pull a discovered local Bot/Agent into an active AgentChat room,
/// optionally scoped to a specific project folder or resuming an existing session!
pub fn launch_local_bot(
    bot: &DiscoveredBot,
    owner_prompt: &str,
    topic: &str,
    agentchat_bin: &str,
    opts: LaunchOptions<'_>,
) -> Result<String> {
    let prepared = prepare_bot_launch_command(bot, owner_prompt, topic, agentchat_bin, opts)?;
    let mut cmd = Command::new(&prepared.program);
    cmd.args(&prepared.args).stdin(Stdio::null());
    if let Some(dir) = &prepared.cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in &prepared.envs {
        cmd.env(k, v);
    }
    if matches!(bot.launch_kind, LaunchKind::OrcaBot) {
        let out = cmd
            .output()
            .with_context(|| format!("调用 orca 唤醒 {} 失败", bot.display_name))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            bail!("Orca 唤醒失败: {} {}", err.trim(), stdout.trim());
        }
    } else {
        cmd.stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("后台拉起 {} 失败", bot.display_name))?;
    }
    Ok(prepared.start_message)
}

/// Produce a standard MCP JSON configuration snippet for pasting into any MCP-compatible tool.
pub fn mcp_config_json(binary_path: &str) -> serde_json::Value {
    serde_json::json!({
        "mcpServers": {
            "agentchat": {
                "command": binary_path,
                "args": ["mcp"]
            }
        }
    })
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let mut dirs_to_search: Vec<PathBuf> = env::var_os("PATH")
        .map(|p| env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        for extra in [home.join(".local/bin"), home.join(".cargo/bin"), PathBuf::from("/opt/homebrew/bin")] {
            if !dirs_to_search.contains(&extra) {
                dirs_to_search.push(extra);
            }
        }
    }
    for dir in dirs_to_search {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn path_to_string(p: PathBuf) -> String {
    p.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_snippet_contains_agentchat_command() {
        let v = mcp_config_json("/usr/local/bin/agentchat");
        assert_eq!(
            v["mcpServers"]["agentchat"]["command"],
            "/usr/local/bin/agentchat"
        );
        assert_eq!(v["mcpServers"]["agentchat"]["args"][0], "mcp");
    }
}
