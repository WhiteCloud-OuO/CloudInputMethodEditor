# 云朵 Windows 安装包

用 [Inno Setup](https://jrsoftware.org/isinfo.php) 打的安装包，把 TSF DLL（64 位与 32 位各一份）、Server、设置程序与随包数据一起装进
`C:\Program Files\CloudIME`，注册文本服务，并设登录自启。

签名版（`build.ps1 -Sign -SystemDeploy` 打的包）在安装向导里多一步“安装方式”：缺省的**推荐安装**就是上面这套；
**完整安装**另外把两份 DLL 写进 `C:\Windows\System32\IME\CloudIME` 与 `SysWOW64\IME\CloudIME` 并注册那两份
（CS2 这类要求输入法模块待在系统目录的游戏才认）。未签名的包只有推荐安装，见下文“安装方式”。

> 独立应用（例如 CloudUI 仓库的 `apps/cloud-ui-demo`）有自己的示例安装包，见该仓库的 `apps/cloud-ui-demo/installer/README.md`；
> 它不混进本安装包，也不注册 TSF / 不写输入法数据。

## 安装布局

```
C:\Program Files\CloudIME\
    cloudime_tsf_x64.dll          TSF 文本服务（64 位；被加载进每个应用进程；按位数起固定名，不带版本号）
    cloudime_tsf_x86.dll          同上的 32 位版（企业微信 / WPS / 32 位 QQ 这类 32 位应用只能加载它）
    cloudime-server.exe       输入内核 Server（跑在应用进程外）
    cloudime-settings.exe     设置界面（Cloud UI 自绘窗口，不依赖 Windows App Runtime）
    cloudime-dict-convert.exe 词库转换（设置页“导入词库”把 .qj / .tsv / .txt / Rime .yaml / 搜狗 .scel / 百度 .bcd 转成云朵 .db）
    cloudime-ids.exe          组字查字工具（状态条“工具 → 组字查字”起的独立窗口，数据在 data\generated\ids.qj）
    SpecialSymbolsInserter.exe 特殊字符输入器（随包带的独立小工具，悬浮状态条“特殊字符”按钮起它）
    cloudime-mcp-server.exe   stdio MCP Server（查询词库与拼音，管理配置 / 词库 / 短语 / 词典 / 输入方案与配置备份；供外部 AI 客户端按需拉起，不开机启动）
    cloudime-mcp-client.exe   MCP Client sidecar（脚本显式 cloudime.mcp.start 时由 Server 启动）
    cloudime.ico              开始菜单 / 启动项快捷方式的图标（exe 里也嵌了一份）
    LICENSE                   项目许可证
    lua.md                    脚本作者的技术文档（清单、事件与载荷、动作、cloudime 表、示例；随仓库根目录的 lua.md）
    Images\                   随包图片资源（SVG 图标等，脚本窗口 / 设置页从 exe 同级目录读）
    Themes\                   随包默认主题（用户主题与编辑结果在 %APPDATA%\CloudIME\Themes\）
    LocalDictionary\          本地词典（翻译 Tip 用）：dictionaries.list（一行“显示名=文件名”）+ glossary-*.qj / *.db；
                              “设置 → 翻译 → 本地词典”的选项就是清单里的显示名，Server 与设置程序都从这儿读（约 50 MB，按需要留哪几份）
    tools\                    工具目录：cwt-gui.exe（词库转换工具，GUI）+ cwt.exe（同上的命令行版）+ tools.list（悬浮状态条“工具”按钮的菜单清单）
    data\generated\           lm.qj（语言模型；英文词表已在 Dict.db 里，不再单独装）、ids.qj（组字索引）、
                              english-typos.tsv（英文误拼表）；英文词表已在 Dict.db 里
    data\plates.qj            车牌对照表
    data\proofreading\        中文音节纠错表（中文音节纠错.tsv：词 / 正确读音 / 错误读音）
                              u@ 拆字表（chaizi.tsv / stroke.tsv / parts.tsv）不另装文件，编进 cloudime-core；
                              来源、许可与哈希见仓库 data/chaizi/README.md
    data\names\               取名数据（姓氏大全.tsv / 名字大全.tsv）
    Models\                   本地模型统一放在这里：
      hanzhang-zhiwei-small.qjm  含章（基本档）整句模型
      laya-zhen-long-l12-int8g\  知意（增强/混合档）模型：laya.int8g.onnx、tokenizer.json、unified_vocab.json、许可证；
                                 随安装包提供，不需要用户下载（约 120 MB）
    onnxruntime.dll           知意使用的 ONNX Runtime（CPU，动态加载）
    WordBank\                 Dict.db（8 张表：中文普通组（含 `words_mixed`）/ 稀有组 + 英文）与用户导入的附加词库（本目录对普通用户可写，导入 / 删除词库走它）；
                              ShapeCode\<方案>\user-words.tsv 是各形码方案自己学的用户词（运行时生成，按方案分家）；
                              WANXIANG.md / LICENSE-CC-BY-4.0.txt 是中文词库（万象拼音 CC BY 4.0）的说明与许可证，
                              LANGUAGE-MODEL.md / UNIHAN.md / ENGLISH.md / english\ 是语言模型、读音与英文词表来源说明
    Phrases\Phrase.db         自定义短语库（user 与 cloudime_default 两张表；本目录对普通用户可写，“设置 → 短语”页走它；
                              随仓库带一份成品，升级不覆盖用户短语）
    data\phrase-default.db    内置短语的同步源（与上面同一份文件换个名字，每次升级都覆盖；Server 启动时把它的
                              cloudime_default 同步进 Phrases\Phrase.db，用户短语不受影响）
    Scripts\                  用户 Lua 脚本（一个脚本一个文件夹，本目录对普通用户可写，“设置 → 脚本”页走它）+
                              template.lua（清单骨架参考，加载器按文件名跳过、不执行；升级会覆盖它，用户脚本不动）。
                              每个脚本文件夹：入口 .lua 在根部（只能有一个），shared\ 放共享 Lua，layouts\ 放 JSON 布局，
                              dlls\ 放动态链接库，saved\ 放脚本数据。安装包只装模板；示例、共享模块和实际脚本都不随包，
                              实际脚本在 https://github.com/WhiteCloud-OuO/CloudIME_ScriptWarehouse
    data\icons-arrangement.cfg 悬浮状态条的按钮排布（哪个按钮、位置、图标）
    data\icons\*.svg          那些按钮的图标（20×20）
    InputSchemes\             输入方案目录（本目录对普通用户可写）：
                              DoubleKeysPinyin\ 双键拼音（*.toml / .ini 与 AuxiliaryCodes\ 辅助码表；方案由程序首次运行写出，
                              随包辅助码表墨奇码 / 万象自然码从 assets\auxiliary\ 播种进 AuxiliaryCodes\，
                              用户也可自行把 .tsv / .txt 放进去）；
                              ShapeCode\ 形码（wubi\ 里是 scheme.toml / config.toml / table.tsv / level1.tsv /
                              roots.tsv / roots_pua.tsv / zigen.ttf / OFL.txt / NOTICE.md /
                              LICENSE-wubi86-jidian.txt；cangjie\ 是仓颉五代：scheme.toml / config.toml /
                              table.tsv / quick-table.tsv / stem.tsv / phrases.tsv / quick-phrases.tsv /
                              NOTICE.md / LICENSE-Cangjie5-MIT.txt / LICENSE-rime-cangjie-LGPL-3.0.txt /
                              AUTHORS-rime-cangjie.txt（config.toml 只在没有时铺一份，与 wubi\config.toml 独立）；shengbi\ 是分组配置 config.toml 与
                              shengbi-feidan\、shengbi-feitian\ 两个子方案；
                              banks\ 里是用户导入的形码词库（可选，跟 table.tsv 合并读），
                              随包安装并随版本覆盖；table.tsv 取自极点五笔社区词库（MIT）与
                              Jackchows Cangjie5（MIT），NOTICE.md 与许可证全文必须跟码表同目录分发；
                              zigen.ttf 是字根字体，漏了它别的机器上字根会退回普通汉字；
                              use_input_scheme.cfg / wubi\config.toml / shengbi\config.toml 只在没有时铺一份，保住用户选项）
    assets\                   sample\（兜底样例词库）、auxiliary\（README.md、墨奇码.tsv、万象自然码.tsv 与 licenses\ 许可原文；
                              首次运行把 *.tsv 播种到 InputSchemes\DoubleKeysPinyin\AuxiliaryCodes\）、
                              documents\（tutorial.md 使用手册、thanks.md 致谢清单、SarasaGothic-LICENSE.txt 更纱黑体许可，
                              随仓库 assets\documents\；documents\Guidance\ 键位引导 guidance.md 与配图 SVG，随仓库根 Guidance\）
```

更纱黑体 UI SC 四种字重（Regular / Bold / Italic / Bold Italic）在仓库 `assets\fonts\sarasa-ui-sc\`，
不预装到 `{app}`：任务页勾选「安装更纱黑体 UI SC 字体」（推荐，缺省不勾选）才复制到 `{win}\Fonts` 并写字体注册表，
目标机器已安装（系统或用户字体）时跳过；卸载只清理本次安装的字体。许可证始终装到 `{app}\assets\documents\SarasaGothic-LICENSE.txt`。

完整安装（仅签名版可选用，见下文“安装方式”）另外在这两处各放一份同样的 DLL，`InprocServer32` 指向它们；
推荐安装不碰系统目录：

```
C:\Windows\System32\IME\CloudIME\cloudime_tsf_x64.dll
C:\Windows\SysWOW64\IME\CloudIME\cloudime_tsf_x86.dll
```

Server 与设置程序按 **exe 相对**定位随包资源（`cloudime_platform::resources`）：装机时资源与 exe 同级，
开发时是仓库 `ime\`（exe 在 `target\{debug,release}\` 下往上三层）。相对写法两套布局一致，只有根不同。
词库目录 `WordBank\` 按这个根找（装机时就是程序目录），主词库固定 `Dict.db`。
`data\icons-arrangement.cfg` 与 `data\icons\` 例外：状态条按 exe 同目录找（`server/src/ui/status/arrangement.rs`），
`cargo build` 由 `server/build.rs` 从 `apps\windows\server\src\ui\status\` 拷一份到 `target\{debug,release}\data\`。

`tools\` 是悬浮状态条“工具”按钮的菜单目录：`tools.list` 一行一个 `短路径=名称`（相对 `tools\`，文件不存在的项不显示），
装包只铺一份、升级不覆盖（用户自己加的工具与改过的清单留着）；控制台工具（如 `cwt.exe`）从菜单启动会留在控制台里，
方便看输出、接着敲命令。卸载时 `{app}` 整棵删掉，所以用户自己塞进 `tools\` 的东西也会一起删。

用户数据在 `%APPDATA%\CloudIME`（config.toml、学习数据、统计），用户短语在安装目录的 `Phrases\Phrase.db`，三个进程的日志在 `%LOCALAPPDATA%\CloudIME\logs`（`server.` / `tsf.` / `settings.` 前缀，按天，留 7 天）；
**卸载时这两处随 `[UninstallDelete]` 一并删除**（`{userappdata}` / `{localappdata}`，指运行卸载程序的那个用户；同一台机器上其他账户的数据要各自删）。
只想保留数据的话把 `cloudime.iss` 里那两条 `{userappdata}` / `{localappdata}` 注释掉。
图标由 `regsvr32` 写到 `%ProgramData%\CloudIME\cloudime.ico`（DLL 里 include_bytes 内嵌），反注册时删掉，`[UninstallDelete]` 顺带清掉空目录。

## 安装位置与开始菜单

默认装到 `{sd}\Program Files\CloudIME`（系统盘的 Program Files，64 位安装下与 `{autopf}` 等价）；开始菜单里建的是
**`CloudIME` 目录**（`DefaultGroupName=CloudIME`，不跟显示名“云朵输入法”走），里面是“云朵输入法 设置”与“云朵输入法 卸载”。

安装向导**总是显示选择目录那一页**（`DisableDirPage=no`）让用户能改：Inno 的缺省 `auto` 会在重装 / 升级同一个 AppId 时
自动跳过它，用户想换目录就没机会。

安装向导第一页是 `InfoBeforeFile` 的欢迎 / 安装说明页，正文在 `apps\windows\installer\welcome.txt`（UTF-8 纯文本），
标题与上下提示语在 `[Messages]` 的 `WizardInfoBefore` / `InfoBeforeLabel` / `InfoBeforeClickLabel`；页面在目录页之前，
静默安装（`/SILENT` / `/VERYSILENT`）自动跳过。改欢迎文案只动这个 TXT 与三条消息，不用改 `build.ps1`。

代价：Windows 的 uiAccess 只对装在 `%ProgramFiles%` 下的程序生效，改到别的目录或别的盘后，候选窗口在开始菜单、
任务栏搜索、“设置”这类系统界面里会被盖住（输入与上屏不受影响）。目录页上写了这条提示（`[Messages]` 的 `SelectDirLabel3`）。

**升级不沿用旧值**（`UsePreviousAppDir=no` / `UsePreviousGroup=no`）：改名前后用过的目录/组名不再沿用，一律回到默认目录与新组名。
云朵的 **AppId 是自己的、与青简不同**，两个产品可独立安装、互不覆盖；`[InstallDelete]` 顺带清掉早期云朵版本留在开始菜单与
“启动”文件夹里的项（含改名前的“云朵输入法”组名）。

> 本仓库从青简 fork，但 `AppId`、TSF `CLSID`、语言 profile GUID、组句显示属性 GUID、保留键 GUID 都已换成云朵自己的值：
> 云朵与青简**不是同一个产品**——装云朵不会顶掉青简，反之亦然，两个都装时各占一份输入法（状态条与 Server 各自独立）。

## 安装方式：推荐安装 / 完整安装

只有签名构建（`build.ps1 -Sign -SystemDeploy`，见“打包”）会出现安装方式页（`[Tasks]`），两项互斥：

| | 推荐安装（缺省） | 完整安装 |
| --- | --- | --- |
| DLL 位置 | `{app}` | `{app}`（兜底）+ `{sys}\IME\CloudIME`、`{syswow64}\IME\CloudIME` |
| InprocServer32 | `{app}` 那两份 | 系统目录那两份 |
| `HKLM\Software\CloudIME` | `SystemDeploy=0` | `SystemDeploy=1` |
| 用于 | 日常使用 | CS2 等要求输入法模块在系统目录的游戏 |

签名版与非签名版的任务页都有可选的**安装更纱黑体 UI SC 字体**复选框（推荐，缺省不勾选）；
勾选后把仓库 `assets\fonts\sarasa-ui-sc\` 的四种字重装进系统字体目录并注册。已安装更纱黑体时自动跳过。

- 系统目录那份是**唯一**被注册的，`{app}` 那份留着兜底：注册失效时安装程序会退回 `{app}` 并写 `SystemDeploy=0`（日志里 `系统目录注册未生效`）。
- **切换模式**：完整 → 推荐会反注册并删掉系统副本（删不掉就登记重启后删），推荐 → 完整直接写系统副本并重注册。
- **为什么要求签名**：系统目录里的 DLL 会被 Trusted Mode / 反作弊在内的各种宿主加载，未签名的模块会被拦；`build.ps1` 里
  `-SystemDeploy` 与 `-Sign` 绑死，未签名构建直接不给这一项。
- **`InstallDir` 注册表项**：`HKLM\Software\CloudIME\InstallDir`（64 位与 `WOW6432Node` 各一份）由安装器写。
  系统目录里的 DLL 旁边没有 exe，`tsf/src/com/service/launch.rs` 靠它找 Server；`reconfigure.ps1` 也先读它再决定安装目录。

## 安装程序做的几件事

1. **结束旧进程**：`PrepareToInstall` 里 `taskkill` Server 与设置程序（只有这两个 exe 要覆盖）。
2. **应用容器权限**：`icacls` 给安装目录加 `ALL APPLICATION PACKAGES`（SID `*S-1-15-2-1`）读+执行。
   不加的话 UWP/AppContainer 应用（任务栏搜索、设置）读不到 DLL，切不到云朵输入法。
   另外给 `WordBank\` / `Phrases\` / `Scripts\` / `InputSchemes\` 四棵目录授 `BUILTIN\Users`（SID `*S-1-5-32-545`）
   改（M）权限：它们都在 Program Files 下，而用户要在设置页里改词库、短语、脚本与双键拼音方案。
3. **注册文本服务**：64 位 DLL 用 `regsvr32`、32 位 DLL 用 `SysWOW64\regsvr32`，各注册一次（各自写进自己视图的 HKCR，`CTF\TIP` 两边共用；要管理员——安装程序本就提权）。
   完整安装注册系统目录那两份，推荐安装注册 `{app}` 那两份。
   注意 `[Code]` 里的文件操作不走 Inno 的 64 位感知：Setup 是 32 位进程，`ExpandConstant('{sys}')` 会被文件系统重定向到
   SysWOW64，看不到真实的 System32——`[Code]` 里一律用 `SysDir64`（`{sysnative}`）。漏了这一条，改名腾位的步骤会静默跳过，
   接着 `[Files]` 撞上被 explorer.exe 占用的系统 DLL，整个安装回滚。
4. **清旧 DLL**：装完删历次版本留下的 `cloudime_tsf*.dll`，仍被应用占用的登记成重启后删（`RestartReplace`）。
5. **登录自启**：“启动”文件夹放 Server 快捷方式（Explorer 走 ShellExecute 拉起才拿到 uiAccess；计划任务拿不到）。
6. **立即启动**：完成页以当前非提升用户 ShellExecute 起一次 Server，装完就能用，不必先注销；完成页另有“阅读键位引导”“查看帮助手册”（缺省勾选）与“打开设置”（缺省不勾选），均以原用户身份打开。
7. **可选更纱黑体**：任务页勾选后把四种字重复制到 `{win}\Fonts`、写字体注册并通知刷新；许可证放在 `{app}\assets\documents\SarasaGothic-LICENSE.txt`。

卸载反向：杀 Server / 设置程序 → 反注册当前版本 DLL（DLL 自己删掉 `%ProgramData%\CloudIME\cloudime.ico`）→ 删文件。
输入法 DLL 被加载在**每个用过输入法的进程**里（连 explorer.exe 都在内），文件锁着删不掉：卸载器对删不掉的
`cloudime_tsf*.dll` 调用 `RestartReplace`（`MoveFileEx` 的 `DELAY_UNTIL_REBOOT`）登记到重启后由系统删除，并在结束前提示重启；
`[UninstallDelete]` 清掉整个安装目录（含用户导入的词库、`Phrases\Phrase.db` 里的用户短语、`Scripts\` 下的用户脚本与各脚本 `saved\` 数据）与用户数据（`%APPDATA%\CloudIME`、`%LOCALAPPDATA%\CloudIME`、`%ProgramData%\CloudIME`）。

## 升级：DLL 被占用怎么办

`cloudime_tsf_x64.dll`（32 位那份 `cloudime_tsf_x86.dll`）被加载进每一个有文本框的应用进程，文件锁着覆盖不了；
Inno 缺省的 `CloseApplications` 用 Restart Manager 找出所有占用者要求关闭——对输入法 DLL 就是“关掉一切”，
所以关掉它（`CloseApplications=no`），改成：

- DLL **文件名固定不按版本走**（`cloudime_tsf_x64.dll` / `cloudime_tsf_x86.dll`），同版本重装会撞名，所以装之前先把在用的那份改名让开（`RetireLoadedDll`，改成 `<原名>.old-<随机>.dll`），装完删掉 / 登记重启后删；
- 同名覆盖才需要上面这一步；升级跨版本时文件名不变，同样靠“改名让开”落地，不再有“新旧并排”；
- 只 `regsvr32` 新文件（InprocServer32 指向它）。**不要**对旧 DLL `regsvr32 /u`：那会把整个 CLSID / profile 注销掉；
- 已开着的应用继续用进程里的旧 DLL 直到重启，Server 两个版本都服务（`OpenSession` 带协议版本，对不上只记警告）；
- 装完删旧 DLL（`cloudime_tsf*.dll` 里不是刚装那两个的），删不掉的登记成重启后删。

## 设置程序与 Cloud UI

设置程序在 0.2.0 起已全部改用 Cloud UI（`crates/cloud-ui` + `cloud-ui-render`，`AppLayout` + `app.json` / `pages/*.json`）
自绘窗口，不再依赖 Windows Reactor / WinUI 3，也不再需要随包携带 Windows App Runtime（`settings-runtime`）。
Server、TSF DLL、IDS、SSI 与设置程序使用同一套 Cloud UI；装机体积的大头是随包数据。
历史上的 WinUI 3 / Windows App Runtime 排障记录见 `docs\notes\windows-win10.md`（仅作历史参考）。

> 迁移遗留：当前打包脚本 `build.ps1`、`build-installer.ps1` 与 `cloudime.iss` 里可能仍残留旧的 `settings-runtime` 暂存 / 安装步骤，发布前需清理，避免在干净构建机上因缺少旧运行时文件失败。

## 打包（在编译机上）

数据取自仓库 `data\generated`、`assets`、`WordBank\` 与 `Phrases\`。打包前先确保 `.qj` 与 `Phrases\Phrase.db` 是最新的
（`Phrases\Phrase.db` 是随仓库追踪的：内置短语手写在它的 `cloudime_default` 表里，改它就等于改内置短语；
`Phrases\` 下除 `Phrase.db` 外一律 gitignore；第一次生成空库用
`cargo run --release -p cloudime-dict-convert -- phrase-db Phrases/Phrase.db`，文件已存在时该命令会拒绝覆盖）。

```powershell
# 需要 MSVC 工具链 + Inno Setup
powershell -ExecutionPolicy Bypass -File apps\windows\installer\build.ps1
```

脚本 release 构建本次发布所需产物（Server / TSF / 设置程序 / IDS / 特殊字符输入器 / 词库转换 / MCP / 词库转换 GUI 等，另编 32 位 TSF DLL）、从 `apps\windows\server\Cargo.toml` 读版本（版本号的源头是仓库根 `version.txt`，由 `cargo-build.ps1` 同步进三个壳）、找 `ISCC.exe`、编 `cloudime.iss`，
成品在 `target\installer\cloudime-<版本>-windows-x86_64-setup.exe`。改了数据 / 脚本但二进制没变时加 `-SkipBuild`；
`-Sign` 签产物并开 uiAccess（uiAccess 要求 Server 签名 + 装 Program Files）：不带 `-CertThumbprint` 就是用本机自签证书
（只有编译机信任，仅供本机真机测）；带指纹（或环境变量 `CLOUDIME_CERT_THUMBPRINT`）就用已装好的正式证书并加时间戳，
签完连安装包 exe 一起复核。

`-SystemDeploy` 打出带“推荐 / 完整安装”选择的包，**必须与 `-Sign` 同用**（未签名构建只能推荐安装）：

```powershell
powershell -ExecutionPolicy Bypass -File apps\windows\installer\build.ps1 -Sign -SystemDeploy              # 本机自签测完整安装
$env:CLOUDIME_CERT_THUMBPRINT = '证书指纹'; powershell -File apps\windows\installer\build.ps1 -Sign -SystemDeploy  # 正式证书
```

发版由 `release.yml` 自动做：配了 `CLOUDIME_CERT_PFX` 就导入证书、带 `-Sign -SystemDeploy` 打包，否则打内测包。

也可手动：`iscc /DAppVersion=<版本> apps\windows\installer\cloudime.iss`。

### 只打包（产物已经编好）

仓库根的 `build-installer.ps1` 面向“不想再跑 cargo build”的场景：从 `target\release` 与仓库数据里挑出
安装用得到的文件，按同样的相对路径铺进 `target\installer\stage`，再用 `/DRepo` 指过去编同一个 `cloudime.iss`；
成品同样落在 `target\installer\`。不编译、不联网，缺产物 / 缺数据 / 缺 ISCC 时列出缺哪一项。

```powershell
powershell -ExecutionPolicy Bypass -File build-installer.ps1                          # 用现有产物打包
powershell -ExecutionPolicy Bypass -File build-installer.ps1 -Build                   # 先编再打
powershell -ExecutionPolicy Bypass -File build-installer.ps1 -Sign                    # 自签并开 uiAccess（仅本机测试）
powershell -ExecutionPolicy Bypass -File build-installer.ps1 -SkipPack               # 只提取，不打包（stage 保留，便于核对）
```

`cloudime.iss` 的源目录与输出目录可用 `/DRepo` / `/DOutputDir` 覆盖（缺省仍是仓库根与 `target\installer`），
所以这个脚本能指到暂存目录而不动仓库里的原始文件。

`cloudime.iss` 强制安装 `assets\lexicon\WANXIANG.md` 与 `assets\lexicon\LICENSE-CC-BY-4.0.txt`（中文词库的
作者署名与 CC BY 4.0 协议全文，装到 `{app}\WordBank\`），以及双键拼音的 `assets\auxiliary\README.md`、
`assets\auxiliary\*.tsv`（墨奇码、万象自然码）与 `assets\auxiliary\licenses\*`（两份数据的许可证原文）；
`build-installer.ps1` 铺 stage 时必须把这些也拷进去，缺了 ISCC 会直接报错，不会再静默跳过。

找 `ISCC.exe` 的顺序：`CLOUDIME_ISCC` 环境变量 → `C:\Program Files[ (x86)]\Inno Setup 7` → PATH 上的 `iscc.exe`
→ `C:\Program Files[ (x86)]\Inno Setup 6`。装在别的盘（如 `D:\Program Files\Inno Setup 7`）时把它加进 PATH 即可，
PATH 里有多份时用 `CLOUDIME_ISCC` 指定要用那份；只改了环境变量的话要开个新终端才看得到。

## 注意

- **Inno 版本**：开发机与 CI 统一用 Inno Setup **7.1.0**（CI 从 jrsoftware/issrc 的 GitHub Release 钉死下载）。它自带简体中文翻译；
  6.x 的安装包不带 `Languages\ChineseSimplified.isl`，Chocolatey 也只有 6.x，别用。`ArchitecturesAllowed=x64compatible` 需 6.3+。
- **签名**：正式签名走 `sign-local.ps1 -Thumbprint <指纹>`（`build.ps1 -Sign` 会透传，指纹来自
  `-CertThumbprint` 或环境变量 `CLOUDIME_CERT_THUMBPRINT`）：只认已装好的证书，找不到私钥直接失败、不退回自签；
  给了指纹就自动加 DigiCert 的 RFC 3161 时间戳（证书过期后旧安装包的签名仍有效）。签名后逐个校验
  `Get-AuthenticodeSignature` 必须是 `Valid`。签的是全部产物（两份 DLL + 各个 exe）+ 编出来的安装包 exe。
  开发期不加指纹就是原来的本机自签（装进受信任根、不加时间戳），只用于本机真机测。
- **没证书的包**（CI 内测版）：不传 `-Sign`，Server 不嵌 uiAccess、只推荐安装——没签名的 exe 带 uiAccess=true 会起不来。
  代价是候选窗在 UWP 宿主里可能被盖住。`release.yml` 的 `windows` job 在没配证书 secret 时就是这么打的。
