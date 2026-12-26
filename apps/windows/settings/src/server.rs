//! 与输入法服务（Server）的一次性交互：现在只有「请它重启」这一条。
//!
//! 和任务栏右键菜单的「重启输入法服务」走**同一条路**：往它的命名管道发一条
//! `ClientMessage::Indicator { RestartServer }`。Server 收到后自己起一个新实例（带 `--wait-pid`，
//! 等本进程退出再占管道），回完这一包就退出 —— 新实例几秒后接管，各应用里的 DLL 会重新连上。
//!
//! 这条消息 Server 不回包（`dispatch` 回 `None`），所以发完就完、不用等回包。
//!
//! 设置程序平时不跟 Server 通信（配置写 `config.toml`，Server 自己热加载），这里是唯一的例外。

use cloudime_platform::protocol::{
    ClientMessage, DEFAULT_PIPE_NAME, IndicatorCommand, ServerMessage, SessionId, read_message,
    write_message,
};

/// 设置页改自造词的结果：服务没在跑（可以退回直接改文件）还是服务明确拒绝了这次修改。
pub(crate) enum UserWordError {
    /// 连不上服务（管道不存在 / 打不开）：设置页自己改文件。
    Unreachable(String),
    /// 服务回了失败（词条不存在、权重不合法等）。
    Rejected(String),
}

impl UserWordError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Unreachable(message) | Self::Rejected(message) => message,
        }
    }
}

/// 请正在跑的输入法服务改 / 删一条用户自造词，并等它的回包。
/// 服务连不上时返回 [`UserWordError::Unreachable`]，设置页会退回直接改词库文件。
pub(crate) fn user_word(text: &str, weight: Option<f64>) -> Result<(), UserWordError> {
    user_word_on(DEFAULT_PIPE_NAME, text, weight)
}

fn user_word_on(name: &str, text: &str, weight: Option<f64>) -> Result<(), UserWordError> {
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

/// 请正在跑的 Server 清空全部个人学习数据（内存与磁盘一起清）。
pub(crate) fn reset_learning() -> Result<(), String> {
    reset_learning_on(DEFAULT_PIPE_NAME)
}

fn reset_learning_on(name: &str) -> Result<(), String> {
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(|error| format!("连不上输入法服务（{name}）：{error}"))?;
    let message = ClientMessage::ResetLearning {
        session: SessionId(0),
    };
    write_message(&mut pipe, &message)
        .map_err(|error| format!("发送重置学习数据请求失败：{error}"))?;
    let reply: ServerMessage = read_message(&mut pipe)
        .map_err(|error| format!("读取重置结果失败：{error}"))?
        .ok_or_else(|| "输入法服务没有回包".to_owned())?;
    match reply {
        ServerMessage::LearningReset { ok: true, .. } => Ok(()),
        ServerMessage::LearningReset {
            ok: false, error, ..
        } => Err(error.unwrap_or_else(|| "输入法服务没有说明原因".to_owned())),
        _ => Err("输入法服务回了意外的消息".to_owned()),
    }
}

/// 让正在跑的 Server 先把学习数据（尤其是 `UserWordBank.db`）落盘再导入配置，
/// 免得它稍后退出时把内存里的旧自造词又写回去。服务没在跑就忽略。
pub(crate) fn flush_learning() {
    // 发一条不存在的删除请求：Server 处理完一定会 flush_learning，不管这条请求成功与否。
    let _ = user_word_on(DEFAULT_PIPE_NAME, "", None);
}

/// 请正在跑的输入法服务重启（与任务栏右键「重启输入法服务」同一条路）。
/// 服务没在跑 / 连不上时返回一句给用户看的原因。
pub(crate) fn restart() -> Result<(), String> {
    restart_on(DEFAULT_PIPE_NAME)
}

/// 连 `name` 这条管道发重启指令。管道名做成参数，测试能拿一个不存在的名字走错误分支
///（真连上去会把开发机上正在跑的输入法服务重启掉）。
fn restart_on(name: &str) -> Result<(), String> {
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(|error| format!("连不上输入法服务（{name}）：{error}"))?;
    // 会话号只是给 Server 记日志用，它不解释这个值。
    let message = ClientMessage::Indicator {
        session: SessionId(0),
        command: IndicatorCommand::RestartServer,
    };
    write_message(&mut pipe, &message).map_err(|error| format!("发送重启请求失败：{error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{UserWordError, reset_learning_on, restart_on, user_word_on};

    #[test]
    fn reset_learning_reports_a_missing_server() {
        let error = reset_learning_on(r"\\.\pipe\cloudime-settings-test-no-such-pipe")
            .expect_err("不存在的管道该报错");
        assert!(error.contains("连不上输入法服务"), "{error}");
    }

    /// 服务没在跑（管道不存在）：给一句能看的原因，不 panic。
    #[test]
    fn a_missing_server_reports_a_reason() {
        let error = restart_on(r"\\.\pipe\cloudime-settings-test-no-such-pipe")
            .expect_err("不存在的管道该报错");
        assert!(error.contains("连不上输入法服务"), "{error}");
    }

    /// 服务没在跑：改自造词返回 Unreachable，设置页据此退回直接改文件。
    #[test]
    fn a_missing_server_makes_user_word_edits_fall_back() {
        let error = user_word_on(
            r"\\.\pipe\cloudime-settings-test-no-such-pipe",
            "云",
            Some(1.0),
        )
        .unwrap_err();
        assert!(
            matches!(&error, UserWordError::Unreachable(message) if message.contains("连不上")),
            "{}",
            error.message()
        );
    }
}
