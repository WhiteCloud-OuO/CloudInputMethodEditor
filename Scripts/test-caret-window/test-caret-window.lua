-- 测试：光标位置 + 独立窗口 + AppLayout + 文本编辑 + 列表盒。
--
-- 用法：整个 `Scripts/test-caret-window/` 文件夹放进安装目录的 `Scripts/`（设置页才看得见），
-- 入口 `.lua` 与 `layouts/` 都在里面。
-- 重启输入法服务后，在任意文本编辑器里按 `i` 进 i 模式，选中「光标窗口测试」运行：
--   * 光标上方 30 点摆一块 760 × 640 的独立窗口；上方放不下就改到光标下方 30 点；
--   * 窗口内容来自 `layouts/test-caret-window.json`（Cloud UI AppLayout）：
--     标题、说明、搜索框、普通输入框、确定 / 取消 / 禁用按钮、两个多行编辑框；
--   * 标题栏、最小化 / 最大化 / 关闭由 CloudUI 窗口壳提供，脚本不再自己画关闭按钮；
--   * 「确定」按钮声明 `events.clicked = "confirm"`，点击后关闭窗口；
--   * `disabled_demo` 是 `enabled = false`，鼠标点它不应有任何反应；
--   * 「列表盒」按钮另开 `layouts/test-list-box.json`：1000 行、可滚动、可选中，
--     行模板 `test-list-box-row.json` 是 AppLayout 的静态行；
--   * 搜索框 / 多行编辑框声明 `text_changed` / `key_pressed` / `focused` / `unfocused`，
--     事件回到 `window` 处理器里按 `event.handler` 分发。
-- 运行只负责创建：窗口已经开着时再运行只把窗口提到前台。

cloudime.script{
    name                  = "光标窗口测试",
    description           = "i 模式运行：用 AppLayout 测试光标定位、文本输入、按钮与列表盒",
    api                   = 2,
    trigger_condition     = "manual",
    timeout               = 200,
    sync                  = true,
    handover              = "return",
    on_error              = function(event, message)
        cloudime.log("光标窗口测试出错（" .. event .. "）：" .. message)
    end,
}

local WIDTH, HEIGHT, GAP = 760, 640, 30

local win = nil
local list_win = nil
local waiting = false

local function layout_path()
    return cloudime.layout_path("test-caret-window.json")
end

local function list_layout_path()
    return cloudime.layout_path("test-list-box.json")
end

local function close_list()
    if list_win then
        list_win:close()
        list_win = nil
    end
end

local function close_all()
    close_list()
    if win then
        win:close()
        win = nil
    end
end

local function open_list()
    if list_win then
        list_win:show()
        return
    end
    local path = list_layout_path()
    if not path then
        cloudime.log("光标窗口测试：找不到 layouts/test-list-box.json")
        return
    end
    local items = {}
    for i = 1, 1000 do
        items[i] = {
            title = "列表项 " .. i,
            detail = "第 " .. i .. " 行",
        }
    end
    list_win = cloudime.window.create{
        name = "列表盒测试",
        layout = path,
        data = { items = items },
        interactive = true,
    }
    if list_win then
        list_win:show{ x = 80, y = 80 }
    end
end

-- 按光标矩形摆窗口：优先上方 30，放不下就下方 30；再夹在当前显示器工作区里。
local function place(pos)
    local x = pos.left
    local y = pos.top - GAP - HEIGHT
    if y < pos.work_top then
        y = pos.bottom + GAP
    end
    x = math.max(pos.work_left, math.min(x, pos.work_right - WIDTH))
    y = math.max(pos.work_top, math.min(y, pos.work_bottom - HEIGHT))
    win:show{ x = x, y = y }
end

cloudime.on("manual", function()
    if win then
        win:show()
        return {}
    end
    waiting = true
    cloudime.caret()
    return {}
end)

cloudime.on("caret", function(pos)
    if not waiting then
        return
    end
    waiting = false
    if win then
        return
    end
    local path = layout_path()
    if not path then
        cloudime.log("光标窗口测试：找不到 layouts/test-caret-window.json")
        return
    end
    win = cloudime.window.create{
        name = "光标窗口测试",
        layout = path,
        interactive = true,
    }
    if win then
        place(pos)
    end
end)

cloudime.on("window", function(event)
    if list_win and event.id == list_win.id then
        if event.action == "closed" then
            list_win = nil
        end
        return {}
    end
    if not win or event.id ~= win.id then
        return {}
    end
    if event.action == "closed" then
        win = nil
        close_list()
        return {}
    end

    local handler = event.handler
    if handler == "open_list" then
        open_list()
    elseif handler == "confirm" or handler == "close" then
        close_all()
    elseif handler == "disabled_click" then
        cloudime.log("禁用按钮不应触发点击")
    elseif handler == "search_key" or handler == "notes_key" then
        cloudime.log("按键：" .. tostring(event.control) .. " key=" .. tostring(event.key))
    elseif handler == "search_focus" or handler == "notes_focus" then
        cloudime.log("聚焦：" .. tostring(event.control))
    elseif handler == "search_blur" or handler == "notes_blur" then
        cloudime.log("失焦：" .. tostring(event.control))
    elseif event.action == "selected_index_changed" and event.control == "list" then
        cloudime.log("列表选中：" .. tostring(event.index))
    end
    return {}
end)
