//! 与正在运行的输入法服务（`cloudime-server`）的命名管道交互。
//!
//! 与设置页 `server.rs` 走同一条路：改自造词用 `ClientMessage::UserWord`，
//! 重启用 `ClientMessage::Indicator { RestartServer }`；管道不存在时按「服务没在跑」处理。

use cloudime_platform::protocol::{
    ClientMessage, IndicatorCommand, ServerMessage, SessionId, read_message, write_message,
};

use super::UserWordError;

/// 经 `name` 管道改 / 删一条用户自造词，并等 Server 的回包。
pub fn user_word_on(name: &str, text: &str, weight: Option<f64>) -> Result<(), UserWordError> {
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(|error| {
            UserWordError::Unreachable(format!("连不上输入法服务（{name}）：{error}"))
        })?;
    let message = ClientMessage::UserWord {
        session: SessionId(0),
        text: text.to_owned(),
        weight: weight.map(|weight| weight.round().clamp(1.0, u64::MAX as f64) as u64),
    };
    write_message(&mut pipe, &message)
        .map_err(|error| UserWordError::Unreachable(format!("发送修改请求失败：{error}")))?;
    let reply: ServerMessage = read_message(&mut pipe)
        .map_err(|error| UserWordError::Unreachable(format!("读取修改结果失败：{error}")))?
        .ok_or_else(|| UserWordError::Unreachable("输入法服务没有回包".to_owned()))?;
    match reply {
        ServerMessage::UserWord { ok: true, .. } => Ok(()),
        ServerMessage::UserWord {
            ok: false, error, ..
        } => Err(UserWordError::Rejected(
            error.unwrap_or_else(|| "输入法服务没有说明原因".to_owned()),
        )),
        _ => Err(UserWordError::Rejected(
            "输入法服务回了意外的消息".to_owned(),
        )),
    }
}

/// 请正在跑的 Server 先把学习数据落盘；服务没在跑就忽略。
pub fn flush_learning_on(name: &str) {
    // 发一条不存在的删除请求：Server 处理完一定会 flush_learning，不管这条请求成功与否。
    let _ = user_word_on(name, "", None);
}

/// 请正在跑的输入法服务重启（与设置页 / 任务栏右键同一条路）。
pub fn restart_on(name: &str) -> Result<(), String> {
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(|error| format!("连不上输入法服务（{name}）：{error}"))?;
    let message = ClientMessage::Indicator {
        session: SessionId(0),
        command: IndicatorCommand::RestartServer,
    };
    write_message(&mut pipe, &message).map_err(|error| format!("发送重启请求失败：{error}"))?;
    Ok(())
}
