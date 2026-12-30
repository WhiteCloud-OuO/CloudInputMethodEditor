-- 示例：云输入候选（异步 HTTP + 候选窗「额外内容」+ 上屏快捷键）。
--
-- 这份在 `Scripts\examples\cloud-input\` 里，**不会被加载**（`examples` 不是一个脚本文件夹）。
-- 想用就把整个 `cloud-input` 文件夹拷到 `Scripts\` 下、改下面的 ENDPOINT 和响应解析、
-- 再按需要改快捷键（建议用 Alt+Enter；快捷键完全由脚本清单定义，没有设置页配置项）。
--
-- 用到的能力（完整说明见安装目录的 lua.md）：
--   * `trigger_condition = "cloud_input"`：同一份脚本既收每次候选更新的 `candidates`
--     事件，也收脚本自己声明的上屏快捷键（这里建议用 Alt+Enter）。快捷键和其他快捷键冲突时
--     输入法不会响应云候选上屏；不要在这里绑输入法自己占用的组合。
--   * 动作 `extra`：写候选窗额外内容；每行可以带一个脚本定义的角标（`badge`，建议用「云」或「☁️」）。
--   * 动作 `commit_with_selected`：上屏时保留组句里已经选中的文本（例如已经选了「云」，
--     云候选是「输入法」，上屏就是「云输入法」）。
--   * `cloudime.http_request` 是异步的：回调里返回的 `extra` 会更新当前候选窗。

local ENDPOINT = "https://example.com/cloud-input?q=" -- 改成你自己的云输入接口

local function url_encode(text)
    return (text:gsub("[^%w%-%._~]", function(c)
        return string.format("%%%02X", string.byte(c))
    end))
end

-- 当前输入串与这一次云候选结果。换拼音 / 重算候选时先作废，避免旧请求回来覆盖新输入。
local current_pinyin = nil
local cloud_text = nil

cloudime.script{
    name                  = "云输入示例",
    description           = "异步请求云候选，显示在候选窗额外内容，建议 Alt+Enter 上屏",
    api                   = 2,
    trigger_condition     = "cloud_input",
    -- 建议用 Alt+Enter；快捷键完全由脚本定义，可按需换成别的组合。
    combination_modifiers = "alt",
    keys                  = { "enter" },
    budget                = 200000,
    timeout               = 3000,
    sync                  = false,     -- 用 HTTP 异步回调
    handover              = "callback", -- 必须与 sync 一致（true ↔ "return"）
    on_error              = function(event, message)
        cloudime.log("云输入出错：" .. event .. " → " .. message)
    end,
    priority              = 0,
}

cloudime.on("candidates", function(list)
    local pinyin = list.pinyin or ""
    current_pinyin = pinyin
    cloud_text = nil
    if pinyin == "" then
        return { extra = false }
    end
    local asked = pinyin
    cloudime.http_request(ENDPOINT .. url_encode(asked), {
        method = "GET",
        timeout_ms = 1500,
    }, function(result, current)
        -- 结果回来时用户已经改了拼音：丢掉这次旧结果。
        if current.pinyin ~= asked or current_pinyin ~= asked then
            return
        end
        local text = result.status == 200 and result.body and result.body:match("^%s*(.-)%s*$")
        if not text or text == "" then
            return { extra = false }
        end
        cloud_text = text
        -- 额外内容的角标也完全由脚本定义；建议用「云」或「☁️」。
        return { extra = { text = text, badge = "云" } }
    end)
    return { extra = false }
end)

cloudime.on("key", function(event)
    -- 只有云输入快捷键这一拍 `event.cloud_commit` 才是 true。
    if event.cloud_commit and cloud_text then
        local text = cloud_text
        cloud_text = nil
        return { commit_with_selected = text }
    end
end)
