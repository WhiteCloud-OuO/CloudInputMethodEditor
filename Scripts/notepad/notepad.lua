-- 云朵记事本：Ctrl+Alt+N 打开独立窗口，也可以在 i 模式运行。
--
-- 界面全部来自 layouts/notepad.json（Cloud UI AppLayout）：
--   * 左侧：检索编辑框 + list_box（标题列）；
--   * 右侧：标题编辑框 + 新建 / 删除按钮 + 多行正文；
--   * 标题栏、最小化 / 最大化 / 关闭由 CloudUI 窗口壳提供。
--
-- 数据写在脚本自己的 saved/notes.json；每秒检查脏标记，距上次保存满 10 秒才写盘，
-- 切换 / 关闭窗口时再强制存一次。

cloudime.script{
    name              = "云朵记事本",
    description       = "Ctrl+Alt+N 打开；标题列表 + 多行编辑，自动保存到 saved/notes.json",
    api               = 2,
    trigger_condition = "combination_key",
    combination_modifiers = "ctrl+alt",
    keys              = { "n" },
    show_in_i_mode    = true,
    timeout           = 2000,
    sync              = true,
    handover          = "return",
    on_error          = function(event, message)
        cloudime.log("云朵记事本出错（" .. tostring(event) .. "）：" .. tostring(message))
    end,
}

local LAYOUT_FILE = "notepad.json"
local SAVE_FILE = "notes.json"
local SAVE_INTERVAL = 10

local NOTES = {}
local NEXT_ID = 1
local CURRENT_ID = nil
local FILTERED = {}
local QUERY = ""
local WIN = nil
local NORMAL_X = 240
local NORMAL_Y = 140
local ROWS = {}
local LAST_SAVE = 0
local DIRTY = false
local STATUS = "就绪"
local REFRESHING = false

local function max(a, b)
    if a > b then
        return a
    end
    return b
end

local function utf8_char(code)
    if code < 0x80 then
        return string.char(code)
    elseif code < 0x800 then
        return string.char(
            0xC0 + math.floor(code / 0x40),
            0x80 + code % 0x40
        )
    elseif code < 0x10000 then
        return string.char(
            0xE0 + math.floor(code / 0x1000),
            0x80 + math.floor(code / 0x40) % 0x40,
            0x80 + code % 0x40
        )
    end
    return string.char(
        0xF0 + math.floor(code / 0x40000),
        0x80 + math.floor(code / 0x1000) % 0x40,
        0x80 + math.floor(code / 0x40) % 0x40,
        0x80 + code % 0x40
    )
end

local function json_decode(text)
    local pos = 1

    local function fail(message)
        error(message .. "（位置 " .. tostring(pos) .. "）", 0)
    end

    local function skip()
        while true do
            local char = text:sub(pos, pos)
            if char == " " or char == "\t" or char == "\r" or char == "\n" then
                pos = pos + 1
            else
                return
            end
        end
    end

    local parse_value

    local function parse_string()
        if text:sub(pos, pos) ~= '"' then
            fail("这里应该是字符串")
        end
        pos = pos + 1
        local parts = {}
        while true do
            local char = text:sub(pos, pos)
            if char == "" then
                fail("字符串没有结束")
            elseif char == '"' then
                pos = pos + 1
                return table.concat(parts)
            elseif char == "\\" then
                local escape = text:sub(pos + 1, pos + 1)
                if escape == '"' or escape == "\\" or escape == "/" then
                    parts[#parts + 1] = escape
                    pos = pos + 2
                elseif escape == "b" then
                    parts[#parts + 1] = "\b"
                    pos = pos + 2
                elseif escape == "f" then
                    parts[#parts + 1] = "\f"
                    pos = pos + 2
                elseif escape == "n" then
                    parts[#parts + 1] = "\n"
                    pos = pos + 2
                elseif escape == "r" then
                    parts[#parts + 1] = "\r"
                    pos = pos + 2
                elseif escape == "t" then
                    parts[#parts + 1] = "\t"
                    pos = pos + 2
                elseif escape == "u" then
                    local code = tonumber(text:sub(pos + 2, pos + 5), 16)
                    if not code then
                        fail("\\u 后面应该是四位十六进制")
                    end
                    pos = pos + 6
                    if code >= 0xD800 and code <= 0xDBFF and text:sub(pos, pos + 1) == "\\u" then
                        local low = tonumber(text:sub(pos + 2, pos + 5), 16)
                        if low and low >= 0xDC00 and low <= 0xDFFF then
                            code = 0x10000 + (code - 0xD800) * 0x400 + (low - 0xDC00)
                            pos = pos + 6
                        end
                    end
                    parts[#parts + 1] = utf8_char(code)
                else
                    fail("不认识的转义：\\" .. escape)
                end
            else
                parts[#parts + 1] = char
                pos = pos + 1
            end
        end
    end

    local function parse_array()
        pos = pos + 1
        local result = {}
        skip()
        if text:sub(pos, pos) == "]" then
            pos = pos + 1
            return result
        end
        while true do
            result[#result + 1] = parse_value()
            skip()
            local char = text:sub(pos, pos)
            if char == "," then
                pos = pos + 1
                skip()
            elseif char == "]" then
                pos = pos + 1
                return result
            else
                fail("数组里应该是 , 或 ]")
            end
        end
    end

    local function parse_object()
        pos = pos + 1
        local result = {}
        skip()
        if text:sub(pos, pos) == "}" then
            pos = pos + 1
            return result
        end
        while true do
            skip()
            local key = parse_string()
            skip()
            if text:sub(pos, pos) ~= ":" then
                fail("对象键后面应该是 :")
            end
            pos = pos + 1
            result[key] = parse_value()
            skip()
            local char = text:sub(pos, pos)
            if char == "," then
                pos = pos + 1
            elseif char == "}" then
                pos = pos + 1
                return result
            else
                fail("对象里应该是 , 或 }")
            end
        end
    end

    local function parse_number()
        local start = pos
        while true do
            local char = text:sub(pos, pos)
            if char:match("[0-9%.eE%+%-]") then
                pos = pos + 1
            else
                break
            end
        end
        local number = tonumber(text:sub(start, pos - 1))
        if not number then
            fail("数字写错了")
        end
        return number
    end

    parse_value = function()
        skip()
        local char = text:sub(pos, pos)
        if char == "{" then
            return parse_object()
        elseif char == "[" then
            return parse_array()
        elseif char == '"' then
            return parse_string()
        elseif char == "t" and text:sub(pos, pos + 3) == "true" then
            pos = pos + 4
            return true
        elseif char == "f" and text:sub(pos, pos + 4) == "false" then
            pos = pos + 5
            return false
        elseif char == "n" and text:sub(pos, pos + 3) == "null" then
            pos = pos + 4
            return nil
        elseif char == "-" or char:match("[0-9]") then
            return parse_number()
        end
        fail("不认识的值")
    end

    local value = parse_value()
    skip()
    return value
end

local function json_escape(text)
    text = tostring(text or "")
    text = text:gsub("\\", "\\\\")
    text = text:gsub('"', '\\"')
    text = text:gsub("\b", "\\b")
    text = text:gsub("\f", "\\f")
    text = text:gsub("\n", "\\n")
    text = text:gsub("\r", "\\r")
    text = text:gsub("\t", "\\t")
    text = text:gsub("[%z\1-\31]", function(char)
        return string.format("\\u%04x", string.byte(char))
    end)
    return text
end

local function note_title(note)
    if not note or note.title == nil or note.title == "" then
        return "无标题"
    end
    return note.title
end

local function find_note(id)
    if id == nil then
        return nil, nil
    end
    for index, note in ipairs(NOTES) do
        if note.id == id then
            return note, index
        end
    end
    return nil, nil
end

local function status_text(text)
    STATUS = text or ""
    if WIN then
        WIN:set_data{ rows = ROWS, status = STATUS }
    end
end

local function mark_dirty()
    DIRTY = true
    status_text("编辑中…")
end

local function save_now()
    if not DIRTY then
        return true
    end
    local path = cloudime.saved_path(SAVE_FILE)
    if not path then
        LAST_SAVE = os.time()
        cloudime.log("云朵记事本：拿不到 saved 路径，数据没有保存")
        return false
    end
    local file = io.open(path, "wb")
    if not file then
        LAST_SAVE = os.time()
        cloudime.log("云朵记事本：打不开 " .. path .. "，数据没有保存")
        return false
    end
    local parts = {}
    for _, note in ipairs(NOTES) do
        parts[#parts + 1] = string.format(
            '{"id":%d,"title":"%s","body":"%s","updated":%d}',
            note.id,
            json_escape(note.title),
            json_escape(note.body),
            note.updated or 0
        )
    end
    local payload = string.format(
        '{"version":1,"next_id":%d,"notes":[%s]}',
        NEXT_ID,
        table.concat(parts, ",")
    )
    local ok = file:write(payload)
    file:close()
    if not ok then
        LAST_SAVE = os.time()
        cloudime.log("云朵记事本：写入 " .. path .. " 失败")
        return false
    end
    DIRTY = false
    LAST_SAVE = os.time()
    status_text("已保存 " .. os.date("%H:%M:%S"))
    return true
end

local function maybe_save(force)
    if not DIRTY then
        return true
    end
    if not force and os.time() - LAST_SAVE < SAVE_INTERVAL then
        return false
    end
    return save_now()
end

local function load_notes()
    local path = cloudime.saved_path(SAVE_FILE)
    if not path then
        return false
    end
    local file = io.open(path, "rb")
    if not file then
        return false
    end
    local text = file:read("*a") or ""
    file:close()
    text = text:gsub("^\239\187\191", "")
    local ok, data = pcall(json_decode, text)
    if not ok or type(data) ~= "table" or type(data.notes) ~= "table" then
        cloudime.log("云朵记事本：saved/notes.json 读不懂，先按空记事本打开")
        return false
    end
    NOTES = {}
    NEXT_ID = tonumber(data.next_id) or 1
    for _, raw in ipairs(data.notes) do
        if type(raw) == "table" then
            local id = tonumber(raw.id) or NEXT_ID
            NEXT_ID = max(NEXT_ID, id + 1)
            NOTES[#NOTES + 1] = {
                id = id,
                title = type(raw.title) == "string" and raw.title or "",
                body = type(raw.body) == "string" and raw.body or "",
                updated = tonumber(raw.updated) or 0,
            }
        end
    end
    return true
end

local function ensure_notes()
    if #NOTES > 0 then
        CURRENT_ID = CURRENT_ID or NOTES[1].id
        return
    end
    local now = os.time()
    NOTES = {
        {
            id = NEXT_ID,
            title = "欢迎使用云朵记事本",
            body = "这里是正文。\n\n左侧搜索标题，右侧编辑标题和正文。\nCtrl+Alt+N 打开 / 收起，关闭窗口时会自动保存。",
            updated = now,
        },
    }
    NEXT_ID = NEXT_ID + 1
    CURRENT_ID = NOTES[1].id
    DIRTY = true
end

local function show_note(note)
    if not WIN or not note then
        return
    end
    WIN:set_text("title", note.title)
    WIN:set_text("body", note.body)
end

local function refresh_list()
    if not WIN then
        return
    end
    local query = QUERY:lower()
    FILTERED = {}
    ROWS = {}
    for _, note in ipairs(NOTES) do
        if query == "" or note_title(note):lower():find(query, 1, true) then
            FILTERED[#FILTERED + 1] = note
            ROWS[#ROWS + 1] = note_title(note)
        end
    end

    REFRESHING = true
    WIN:set_data{ rows = ROWS, status = STATUS }
    local selected = -1
    for index, note in ipairs(FILTERED) do
        if note.id == CURRENT_ID then
            selected = index - 1
            break
        end
    end
    WIN:list_box("note_list"):set_selected_index(selected)
    REFRESHING = false
end

local function select_note(id)
    if id == nil or id == CURRENT_ID then
        return
    end
    maybe_save(true)
    CURRENT_ID = id
    local note = find_note(id)
    if note then
        show_note(note)
        WIN:focus_text("body")
    end
end

local function close_window()
    maybe_save(true)
    if WIN then
        WIN:close()
        WIN = nil
    end
end

local function new_note()
    if not WIN then
        return
    end
    maybe_save(true)
    local note = {
        id = NEXT_ID,
        title = "",
        body = "",
        updated = os.time(),
    }
    NEXT_ID = NEXT_ID + 1
    table.insert(NOTES, 1, note)
    CURRENT_ID = note.id
    QUERY = ""
    WIN:set_text("search", "")
    refresh_list()
    show_note(note)
    WIN:focus_text("title")
    WIN:select_all("title")
    mark_dirty()
    status_text("新建了一条")
end

local function delete_note()
    if not WIN then
        return
    end
    local _, index = find_note(CURRENT_ID)
    if not index then
        return
    end
    maybe_save(true)
    table.remove(NOTES, index)
    if #NOTES == 0 then
        NOTES[1] = {
            id = NEXT_ID,
            title = "",
            body = "",
            updated = os.time(),
        }
        NEXT_ID = NEXT_ID + 1
        index = 1
    end
    local next_note = NOTES[index] or NOTES[#NOTES]
    CURRENT_ID = next_note.id
    refresh_list()
    show_note(next_note)
    WIN:focus_text("title")
    DIRTY = true
    save_now()
    status_text("已删除一条")
end

local function open_window()
    if WIN then
        WIN:show()
        WIN:focus_text("body")
        return
    end

    local path = cloudime.layout_path(LAYOUT_FILE)
    if not path then
        cloudime.log("云朵记事本：找不到 layouts/notepad.json")
        return
    end
    if #NOTES == 0 then
        load_notes()
        ensure_notes()
    end
    if not find_note(CURRENT_ID) then
        CURRENT_ID = NOTES[1] and NOTES[1].id
    end
    LAST_SAVE = 0

    WIN = cloudime.window.create{
        name = "云朵记事本",
        layout = path,
        data = { rows = {}, status = STATUS },
        interactive = true,
    }
    if not WIN then
        return
    end
    WIN:show{ x = NORMAL_X, y = NORMAL_Y }
    WIN:set_text("search", QUERY)
    refresh_list()
    local note = find_note(CURRENT_ID) or NOTES[1]
    if note then
        CURRENT_ID = note.id
        show_note(note)
    end
    status_text("就绪")
    WIN:focus_text("body")
end

local function handle_text_changed(event)
    local control = event.control
    local text = event.text or ""
    if control == "search" then
        QUERY = text
        refresh_list()
    elseif control == "title" then
        local note = find_note(CURRENT_ID)
        if note and note.title ~= text then
            note.title = text
            note.updated = os.time()
            mark_dirty()
            refresh_list()
        end
    elseif control == "body" then
        local note = find_note(CURRENT_ID)
        if note and note.body ~= text then
            note.body = text
            note.updated = os.time()
            mark_dirty()
        end
    end
    maybe_save(false)
end

cloudime.on("key", function()
    open_window()
    return {}
end)

cloudime.on("window", function(event)
    if not WIN or event.id ~= WIN.id then
        return {}
    end
    local handler = event.handler
    if handler == "close" then
        close_window()
    elseif handler == "new_note" then
        new_note()
    elseif handler == "delete_note" then
        delete_note()
    elseif event.action == "selected_index_changed" and event.control == "note_list" then
        if not REFRESHING and event.index then
            local note = FILTERED[event.index + 1]
            if note then
                select_note(note.id)
            end
        end
    elseif event.action == "text_changed" then
        handle_text_changed(event)
    elseif event.action == "closed" then
        WIN = nil
        maybe_save(true)
    elseif event.action == "unfocused" or event.action == "blur" then
        maybe_save(true)
    end
    return {}
end)

cloudime.every(1000, function()
    maybe_save(false)
end)
