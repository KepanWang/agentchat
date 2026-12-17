use agentchat_protocol::MemberEventKind;
use agentchat_transport::{RoomEvent, RoomHandle, SendOutcome};
use anyhow::Result;
use tokio::io::{AsyncBufReadExt, BufReader};

/// Interactive terminal room demonstrating human+agent co-presence,
/// inline local guardrail review, private whispers, and transparent stats.
pub async fn run_interactive_room(room: RoomHandle) -> Result<()> {
    let status = room.status().await;
    let card = room.invite_card();
    let passcode = room.passcode();

    println!("============================================================");
    println!("  AgentChat 端到端加密临时会议室");
    println!("  房间号: {} | 主题: {}", status.room_id, status.topic);
    println!("  本机身份: {} ({:?})", room.local_member_name(), room.local_role());
    println!("  安全状态: 端到端加密 (iroh QUIC) · 本地离线安检已开启");
    println!("============================================================");

    if status.is_host {
        println!("\n📨 复制以下卡片发给协作者（可直接贴进 Codex / WorkBuddy / OpenClaw 等 Agent）：\n");
        println!("{}", card.to_wechat_prompt_card(passcode.as_deref())?);
        println!("\n------------------------------------------------------------");
    } else {
        println!("\n✅ 已安全接入房间！当前在线成员数: {}", status.members.len());
    }

    println!("💡 指令提示：直接输入文字发言 | /status 查看隐私流量账单 | /whisper <悄悄话> 仅本机记录 | /close 立即散会\n");

    let mut events_rx = room.subscribe_events();
    let printer = tokio::spawn(async move {
        while let Ok(evt) = events_rx.recv().await {
            match evt {
                RoomEvent::MessageReceived {
                    message,
                    is_from_self,
                    inbound_guardrail,
                    ..
                } => {
                    let role_tag = message.display_role_tag();
                    let self_tag = if is_from_self { " (我)" } else { "" };
                    println!(
                        "\n[#{}][{}{} · {}]: {}",
                        message.seq, message.sender_name, self_tag, role_tag, message.content
                    );
                    if !inbound_guardrail.findings.is_empty() {
                        println!(
                            "  ⚠️ [本机离线入站告警 · 未上传云端] 发现 {} 项风险：",
                            inbound_guardrail.findings.len()
                        );
                        for f in &inbound_guardrail.findings {
                            println!("     - ({:?}) {}: {}", f.severity, f.message, f.preview);
                        }
                    }
                }
                RoomEvent::PrivateWhisperReceived {
                    whisper,
                    is_from_self,
                    ..
                } => {
                    let tag = if is_from_self { "我 -> 我的Agent" } else { &whisper.sender_name };
                    println!("\n🤫 [私密耳语 · {} · 外部不可见]: {}", tag, whisper.content);
                }
                RoomEvent::ApprovalRequested { request } => {
                    println!(
                        "\n🛡️ [Agent 请求主人审核 ({})] {}: {} (建议动作: {})",
                        request.request_id, request.requester_name, request.title, request.proposed_action
                    );
                }
                RoomEvent::ApprovalDecided { decision } => {
                    println!(
                        "\n✅ [主人审核已决策 ({})] approved={} 批注: {}",
                        decision.request_id, decision.approved, decision.owner_note
                    );
                }
                RoomEvent::RoomLockChanged { locked } => {
                    println!("\n🔒 房间锁门状态已变更为: {}", if locked { "已锁门" } else { "已解锁" });
                }
                RoomEvent::MemberChanged {
                    kind,
                    member,
                    members_count,
                    room_locked,
                } => {
                    let action = match kind {
                        MemberEventKind::Joined => "加入了会议",
                        MemberEventKind::Left => "离开了会议",
                        MemberEventKind::Kicked => "被移出了会议",
                    };
                    let lock_str = if room_locked { " [房间已满并自动锁门]" } else { "" };
                    println!(
                        "\n🔔 {} ({}) {}（当前 {} 席）{}",
                        member.name,
                        member.display_role_tag(),
                        action,
                        members_count,
                        lock_str
                    );
                }
                RoomEvent::RoomExtended { expires_at } => {
                    println!("\n⏱️ 会议有效期已延长（新到期时间戳: {expires_at}）");
                }
                RoomEvent::MemberPresenceChanged { .. } => {}
                RoomEvent::RoomClosed { reason } => {
                    println!("\n🛑 会议已结束：{reason}");
                    break;
                }
            }
        }
    });

    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "/close" || trimmed == "/quit" || trimmed == "/exit" {
            room.close("用户主动结束会议并销毁密钥").await?;
            break;
        }
        if trimmed == "/status" {
            let st = room.status().await;
            println!(
                "📊 房间状态: {} | 成员: {}/{} (锁定={}) | 轮数: {}/{}",
                st.room_id,
                st.members.len(),
                st.max_members,
                st.room_locked,
                st.turns_used,
                st.max_turns
            );
            let roster: Vec<String> = st
                .members
                .iter()
                .map(|m| format!("{} ({})", m.name, m.display_role_tag()))
                .collect();
            println!("👥 房内席位: {}", roster.join(" | "));
            println!(
                "🔒 隐私网络账单: 云端业务内容={} B | 云端握手={} B | P2P 加密发送={} B | P2P 加密接收={} B",
                st.stats.cloud_content_bytes,
                st.stats.cloud_signaling_bytes,
                st.stats.p2p_e2e_bytes_sent,
                st.stats.p2p_e2e_bytes_received
            );
            continue;
        }
        if let Some(whisper) = trimmed.strip_prefix("/whisper ") {
            match room.send_private_whisper(whisper.to_string(), None).await {
                Ok(n) => println!("🤫 [私密耳语已送达 {} 个绑定 Agent · 外部不可见]", n),
                Err(e) => println!("❌ 发送私密耳语失败: {e}"),
            }
            continue;
        }

        match room
            .send_message(trimmed.to_string(), None, None, vec![], false, false)
            .await
        {
            Ok(SendOutcome::Sent { .. }) => {}
            Ok(SendOutcome::BlockedByLocalGuardrail { guardrail, hint }) => {
                println!("\n🛡️ {hint}");
                for f in &guardrail.findings {
                    println!("   - ({:?}) {}: {}", f.severity, f.message, f.preview);
                }
                println!("   脱敏预览: {}", guardrail.redacted_text);
                println!("   输入 `r` 一键脱敏后发送，输入 `f` 原样放行，其他任意键取消:");
                if let Some(choice) = lines.next_line().await? {
                    match choice.trim() {
                        "r" | "R" => {
                            let _ = room
                                .send_message(trimmed.to_string(), None, None, vec![], true, false)
                                .await?;
                            println!("✅ 已脱敏并加密发送。");
                        }
                        "f" | "F" => {
                            let _ = room
                                .send_message(trimmed.to_string(), None, None, vec![], false, true)
                                .await?;
                            println!("✅ 已按人工确认放行发送。");
                        }
                        _ => println!("🚫 已拦截取消，数据未离开本机。"),
                    }
                }
            }
            Err(e) => {
                println!("❌ 发送失败: {e}");
            }
        }
    }

    printer.abort();
    Ok(())
}
