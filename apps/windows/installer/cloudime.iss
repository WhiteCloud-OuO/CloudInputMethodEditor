; 云朵 Windows 输入法安装脚本（Inno Setup）。
;
; 装到 Program Files\CloudIME（64 位），把 TSF DLL（64 位与 32 位各一份，见 README「安装布局」）、Server、设置程序与随包数据装在一起，
; 然后：① 给安装目录加 ALL APPLICATION PACKAGES 读+执行权限（UWP/AppContainer 应用——任务栏搜索、
; 设置——才能加载 DLL）；② regsvr32 注册文本服务，64 位与 32 位各注册一次（图标落到 %ProgramData%\CloudIME）；
; ③ 在「启动」文件夹放 Server 快捷方式（登录时由 Explorer 走 ShellExecute 拉起，uiAccess 才生效——
;    计划任务直接拉起拿不到 uiAccess）；④ 装完点 Finish 立即以原用户 ShellExecute 起一次 Server，免得先注销。
; 可选组件：任务页可勾选安装更纱黑体 UI SC（缺省不勾选；已安装则跳过），字体与许可证见 assets\fonts 与 assets\documents。
; 卸载反向：删旧任务（若有）、杀 Server、反注册 DLL，删文件与用户数据（%APPDATA%\CloudIME、%LOCALAPPDATA%\CloudIME）；
; DLL 被应用占用时登记成重启后删并提示重启；启动快捷方式 Inno 自动删。
;
; 升级：DLL 被加载进每个应用进程，文件锁着覆盖不了，所以 DLL 按版本起名（cloudime_tsf-<版本>.dll）并排装，
; 注册新的，旧的装完后删（删不掉的登记成重启后删）；已开着的应用继续用旧 DLL 直到重启，Server 两个版本都服务。
; Inno 的 CloseApplications 会用 Restart Manager 找出所有加载了 *.dll 的进程要求关闭——对输入法 DLL 就是关一切，故关掉；
; 只有 Server / 设置程序两个 exe 要覆盖，安装前自己 taskkill。
; Server 杀掉后，正在打字的应用里 DLL 连不上会自己把它拉起来（见 tsf 的 launch.rs），又占住 exe 和 mmap 着的数据：
; 安装 / 卸载期间持有互斥体 Global\CloudIMEInstaller，新 DLL 看到它就不拉；旧版 DLL 不认得它，
; 所以 Server exe 先改名腾位再杀、[Files] 里排最后装，新 exe 落地前 DLL 拉不起任何 Server。
;
; 版本号由打包脚本用 /DAppVersion=... 传入，缺省 0.0.1。用法见本目录 README.md。

#ifndef AppVersion
  #define AppVersion "0.0.1"
#endif
; VersionInfoVersion 只认 a.b.c.d 数字；版本带预发布后缀（0.0.1-alpha.1）时由打包脚本传去掉后缀的数字版本。
#ifndef AppVersionNumeric
  #define AppVersionNumeric AppVersion
#endif
#define AppName "云朵输入法"
#define Publisher "云朵输入法"
#define WebsiteUrl "https://cloudime.im"
; 脚本相对仓库根（ime/）：installer → windows → apps → ime。
; 打包脚本可用 /DRepo=<目录> 指到另一份「同布局」的暂存目录（如 target\installer\stage），
; 只把它当作根去取文件；输出目录同理可用 /DOutputDir 覆盖。
#ifndef Repo
  #define Repo "..\..\.."
#endif
#ifndef OutputDir
  #define OutputDir Repo + "\target\installer"
#endif
; 按位数起固定名的 TSF DLL（不带版本号；Cargo 输出的是 cloudime_tsf.dll，编完由脚本改名，见文件头「升级」）。
#define TsfDll "cloudime_tsf_x64.dll"
#define TsfDll32 "cloudime_tsf_x86.dll"

; 只有签名构建才传 /DSystemDeploy=1：安装向导才出现「推荐安装 / 完整安装」，
; 完整安装才把 DLL 写进 System32\IME\CloudIME / SysWOW64\IME\CloudIME 并注册。
; 未定义时只有推荐安装（只装 Program Files），不碰系统目录。
#ifndef SystemDeploy
  #define SystemDeploy 0
#endif

[Setup]
AppId={{0E048967-806B-4724-80DD-989308F71342}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#Publisher}
AppSupportURL={#WebsiteUrl}
VersionInfoVersion={#AppVersionNumeric}
; 默认装到系统盘的 Program Files\CloudIME（64 位安装下与 {autopf} 等价，显式写出来是为了明确「系统盘」）。
DefaultDirName={sd}\Program Files\CloudIME
; 目录页始终显示：Inno 缺省是 auto，重装 / 升级同一个 AppId 时会自动跳过它，用户想换目录就没机会。
; 注意 uiAccess 只对装在 %ProgramFiles% 下的程序生效：改到别的目录或别的盘后，候选窗在开始菜单、
; 任务栏搜索这类系统界面里会被盖住（输入与上屏不受影响），所以目录页上给了提示（见 [Messages]）。
DisableDirPage=no
; 第一页的欢迎 / 安装说明：InfoBeforeFile 的纯文本页（UTF-8），在目录页之前显示；静默安装自动跳过。
InfoBeforeFile={#Repo}\apps\windows\installer\welcome.txt
; 开始菜单里建一个 CloudIME 目录（不跟显示名「云朵输入法」走）。
DefaultGroupName=CloudIME
DisableProgramGroupPage=yes
; 升级不沿用上次的安装目录与程序组：一律回到默认目录与新组名（改名前后用过的目录不再沿用）。
; 云朵的 AppId 与青简不同，两个产品独立共存、互不覆盖；旧组由 [InstallDelete] 清掉。
UsePreviousAppDir=no
UsePreviousGroup=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 1809 起（Windows App Runtime 的下限，见 docs\notes\windows-win10.md）。
MinVersion=10.0.17763
PrivilegesRequired=admin
; 别让 Restart Manager 去关所有加载了 DLL 的应用（那是每一个有文本框的应用）。
CloseApplications=no
OutputDir={#OutputDir}
OutputBaseFilename=cloudime-{#AppVersion}-windows-x86_64-setup
SetupIconFile={#Repo}\apps\windows\tsf\resources\cloudime.ico
UninstallDisplayIcon={app}\cloudime.ico
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "chs"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Messages]
; 欢迎 / 安装说明页（InfoBeforeFile）：标题与上下提示语；正文在 welcome.txt。
WizardInfoBefore=欢迎使用云朵输入法
InfoBeforeLabel=请先阅读下面的安装说明，然后点击“下一步”继续。
InfoBeforeClickLabel=准备好后，点击“下一步”继续安装。
; 目录页的说明：改目录会让 uiAccess 失效（候选窗盖不住系统界面），在选目录这一步就讲清楚。
SelectDirLabel3=云朵输入法 将被安装到下面指定的文件夹中。
; 任务页：签名版有安装方式，另有可选的更纱黑体字体。
#if SystemDeploy
WizardSelectTasks=选择安装方式与附加任务
SelectTasksDesc=推荐安装只写入 Program Files；完整安装还会把输入法模块写入系统目录并注册（用于 CS2 等游戏）。更纱黑体为可选项，缺省不勾选。
SelectTasksLabel2=请选择云朵输入法的安装方式和附加任务，然后点击下一步。
#else
WizardSelectTasks=选择附加任务
SelectTasksDesc=可选择安装更纱黑体 UI SC 字体（推荐，缺省不勾选）；不安装时设置页与候选窗口回退使用微软雅黑。
SelectTasksLabel2=请选择要安装的附加任务，然后点击下一步。
#endif
; 完成页：DLL 会装进每个应用进程，装之前就开着的应用要用新版必须重启（见文件头「升级」）。
; 这是最容易被误解成「设置/新版没生效」的一点，所以放在完成页明说。
FinishedLabel=云朵输入法 已安装在你的计算机上。建议重新启动计算机以便 云朵输入法 的服务程序正常运行。如果是覆盖升级，请关闭并重新打开正在使用输入法的应用（浏览器、编辑器、Office 等）；这些应用仍在使用旧版输入法模块，重启后才能完整生效。
[Tasks]
#if SystemDeploy
; 两个互斥项：缺省推荐安装；完整安装才会写系统目录并注册（用于 CS2 等需要 Trusted Mode 的游戏）。
Name: "recommended"; Description: "推荐安装（缺省）：只安装到 Program Files，不修改系统目录"; GroupDescription: "安装方式"; Flags: exclusive
Name: "full"; Description: "完整安装：同时写入系统目录（System32 / SysWOW64 的 IME 目录）并注册，用于 CS2 等游戏"; GroupDescription: "安装方式"; Flags: exclusive unchecked
#endif
Name: "sarasa"; Description: "推荐：安装更纱黑体 UI SC 字体（设置页与候选窗口默认使用更纱黑体）"; GroupDescription: "可选字体"; Flags: unchecked
[Files]
; —— 二进制 ——
; DLL 按版本起名并排装；卸载时若仍被占用，登记成重启后删。
Source: "{#Repo}\target\release\cloudime_tsf_x64.dll";      DestDir: "{app}"; DestName: "{#TsfDll}"; Flags: ignoreversion uninsrestartdelete
Source: "{#Repo}\target\i686-pc-windows-msvc\release\cloudime_tsf_x86.dll"; DestDir: "{app}"; DestName: "{#TsfDll32}"; Flags: ignoreversion uninsrestartdelete
#if SystemDeploy
; 完整安装：系统目录副本（InprocServer32 指向这一份；{app} 里的同名文件留作兜底）。
Source: "{#Repo}\target\release\cloudime_tsf_x64.dll"; DestDir: "{sys}\IME\CloudIME"; DestName: "{#TsfDll}"; Flags: ignoreversion uninsrestartdelete; Tasks: full
Source: "{#Repo}\target\i686-pc-windows-msvc\release\cloudime_tsf_x86.dll"; DestDir: "{syswow64}\IME\CloudIME"; DestName: "{#TsfDll32}"; Flags: ignoreversion uninsrestartdelete; Tasks: full
#endif
Source: "{#Repo}\target\release\cloudime-settings.exe"; DestDir: "{app}"; Flags: ignoreversion
; 词库转换：设置页「导入词库」选到 .qj / .tsv / .txt / Rime .dict.yaml / 搜狗 .scel / 百度 .bcd 时由设置程序调它
Source: "{#Repo}\target\release\cloudime-dict-convert.exe"; DestDir: "{app}"; Flags: ignoreversion
; 组字查字：状态条「工具 → 组字查字」起的独立小窗口，数据在 {app}\data\generated\ids.qj
Source: "{#Repo}\target\release\cloudime-ids.exe"; DestDir: "{app}"; Flags: ignoreversion
; 设置程序自带一份 Windows App Runtime（自包含部署：Windows 10 上机器装的框架包用不了，见 docs\notes\windows-win10.md）；
; 文件由 build.ps1 按 settings-runtime.txt 从 target\release 挑进 target\installer\settings-runtime，必须与 exe 同级。
Source: "{#Repo}\target\installer\settings-runtime\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Repo}\apps\windows\tsf\resources\cloudime.ico"; DestDir: "{app}"; Flags: ignoreversion
; 特殊字符输入器：Rust 程序（apps\windows\ssi），装在 {app} 根目录。
; Server 按自己 exe 旁的固定名起它（悬浮状态条「特殊字符」按钮，ui/mod.rs 的 open_spec_chars）。
Source: "{#Repo}\target\release\SpecialSymbolsInserter.exe"; DestDir: "{app}"; Flags: ignoreversion
; —— 本地词典（翻译 Tip 用）：只随包英文词典；德语 / 西语等在设置「翻译 → 下载其他词典」里获取 ——
; 文件随仓库带（与 cwt-gui、SpecialSymbolsInserter 一样，构建时只拷不编）；Server 与设置程序都从这儿读，
; 设置页「翻译 → 本地词典」的选项就是清单里的显示名。
Source: "{#Repo}\LocalDictionary\glossary-en.db"; DestDir: "{app}\LocalDictionary"; Flags: ignoreversion
Source: "{#Repo}\LocalDictionary\dictionaries.list"; DestDir: "{app}\LocalDictionary"; Flags: ignoreversion
; —— 命令行工具：exe 与「工具」菜单清单装进 {app}\tools；清单只在没有时铺一份，用户自己加的工具与改过的清单升级时留着 ——
Source: "{#Repo}\target\release\cwt.exe"; DestDir: "{app}\tools"; Flags: ignoreversion
; cwt-gui.exe 是随仓库带的可执行文件（VB6 编的成品，放在 cwt-gui\release64\，构建时只拷不编）
Source: "{#Repo}\apps\windows\tools\cloudime-wordbank-transformer\cwt-gui\release64\cwt-gui.exe"; DestDir: "{app}\tools"; Flags: ignoreversion
Source: "{#Repo}\apps\windows\installer\tools.list"; DestDir: "{app}\tools"; Flags: onlyifdoesntexist
; —— 随包生成数据（只装运行时要的 .qj，不装 dev 中间产物）——
Source: "{#Repo}\data\generated\lm.qj";          DestDir: "{app}\data\generated";       Flags: ignoreversion
Source: "{#Repo}\data\generated\ids.qj";         DestDir: "{app}\data\generated";       Flags: ignoreversion
; —— 词库：主词库 Dict.db（中文 + 英文合一份）与用户导入的附加词库都放 WordBank\ ——
; Excludes 挡掉开发机自己的 UserWordBank.db（用户自造词库，运行时生成，绝不能进包）。
Source: "{#Repo}\WordBank\*.db";   DestDir: "{app}\WordBank"; Flags: ignoreversion; Excludes: "UserWordBank.db"
; —— 短语库：安装目录 Phrases\Phrase.db（user 与 cloudime_default 两张表）——
; 用户脚本目录：只装清单骨架参考 template.lua（用户自己的脚本不随包走；升级会覆盖模板）。
; 每个脚本一个文件夹：Scripts\<脚本名>\ 下放入口 .lua 与 shared / layouts / dlls / saved 子目录。
Source: "{#Repo}\Scripts\template.lua"; DestDir: "{app}\Scripts"; Flags: ignoreversion

; —— 主题：安装目录 Themes\ 只放**随包默认**主题（只读）；用户自己编辑 / 新建的主题在
; `%APPDATA%\CloudIME\Themes\`（可写，设置页「主题」页写那里）——
Source: "{#Repo}\Themes\*"; DestDir: "{app}\Themes"; Flags: ignoreversion
; —— 随包图片资源：安装目录 Images\（SVG 图标等，脚本窗口 / 设置页从 exe 同级目录读）——
Source: "{#Repo}\Images\*"; DestDir: "{app}\Images"; Flags: ignoreversion recursesubdirs createallsubdirs
; onlyifdoesntexist：升级别覆盖用户自己的短语；文件随仓库带（内置短语写在 cloudime_default 表里）。
Source: "{#Repo}\Phrases\Phrase.db"; DestDir: "{app}\Phrases"; Flags: onlyifdoesntexist
; 内置短语的同步源：同一份文件换个名字装进 data\，每次升级都覆盖；Server 启动时把它的 cloudime_default
; 同步进 Phrases\Phrase.db（只在不同时替换，user 表不动），升级也能拿到新的内置短语。
Source: "{#Repo}\Phrases\Phrase.db"; DestDir: "{app}\data"; DestName: "phrase-default.db"; Flags: ignoreversion
; —— 本地模型统一装在 {app}\Models\：知意（增强档）随包，不需要用户再下载 ——
Source: "{#Repo}\Models\laya-zhen-long-l12-int8g\*"; DestDir: "{app}\Models\laya-zhen-long-l12-int8g"; Flags: ignoreversion recursesubdirs createallsubdirs
; —— 含章基本模型：只装实际加载的 zhiwei；tongbian 只留作开发备选，不进安装包 ——
Source: "{#Repo}\data\local_models\hanzhang-zhiwei-small.qjm"; DestDir: "{app}\Models"; Flags: ignoreversion skipifsourcedoesntexist
; —— 随 git 的资源 ——
; 文档统一放在安装目录 assets\documents\ 下，随版本覆盖。
Source: "{#Repo}\assets\documents\tutorial.md"; DestDir: "{app}\assets\documents"; Flags: ignoreversion
Source: "{#Repo}\assets\documents\thanks.md"; DestDir: "{app}\assets\documents"; Flags: ignoreversion
; 更纱黑体 UI SC 的许可证：无论是否勾选安装字体都随包放到 assets\documents。
Source: "{#Repo}\assets\documents\SarasaGothic-LICENSE.txt"; DestDir: "{app}\assets\documents"; Flags: ignoreversion
; 可选安装更纱黑体 UI SC 字体：勾选后复制到 Windows 字体目录并注册；缺省不勾选，已安装则跳过。
Source: "{#Repo}\assets\fonts\sarasa-ui-sc\sarasa-ui-sc-regular.ttf"; DestDir: "{win}\Fonts"; Flags: onlyifdoesntexist; Tasks: sarasa; Check: ShouldInstallSarasaFont
Source: "{#Repo}\assets\fonts\sarasa-ui-sc\sarasa-ui-sc-bold.ttf"; DestDir: "{win}\Fonts"; Flags: onlyifdoesntexist; Tasks: sarasa; Check: ShouldInstallSarasaFont
Source: "{#Repo}\assets\fonts\sarasa-ui-sc\sarasa-ui-sc-italic.ttf"; DestDir: "{win}\Fonts"; Flags: onlyifdoesntexist; Tasks: sarasa; Check: ShouldInstallSarasaFont
Source: "{#Repo}\assets\fonts\sarasa-ui-sc\sarasa-ui-sc-bolditalic.ttf"; DestDir: "{win}\Fonts"; Flags: onlyifdoesntexist; Tasks: sarasa; Check: ShouldInstallSarasaFont
; 键位引导（guidance.md 及配图 SVG）一起装进 assets\documents\Guidance\。
Source: "{#Repo}\Guidance\*"; DestDir: "{app}\assets\documents\Guidance"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#Repo}\lua.md"; DestDir: "{app}"; Flags: ignoreversion
; 中文词库许可：万象拼音 CC BY 4.0。说明与全文跟 WordBank\Dict.db 一起装，随版本覆盖。
Source: "{#Repo}\assets\lexicon\WANXIANG.md"; DestDir: "{app}\WordBank"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\LICENSE-CC-BY-4.0.txt"; DestDir: "{app}\WordBank"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\LANGUAGE-MODEL.md"; DestDir: "{app}\WordBank"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\LICENSE-CC-BY-SA-4.0.txt"; DestDir: "{app}\WordBank"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\UNIHAN.md"; DestDir: "{app}\WordBank"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\LICENSE-Unicode-3.0.txt"; DestDir: "{app}\WordBank"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\ENGLISH.md"; DestDir: "{app}\WordBank\english"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\05_english\README.md"; DestDir: "{app}\WordBank\english"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\05_english\sources\*.txt"; DestDir: "{app}\WordBank\english"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\05_english\sources\sources.json"; DestDir: "{app}\WordBank\english"; Flags: ignoreversion
Source: "{#Repo}\assets\lexicon\GLOSSARY.md"; DestDir: "{app}\LocalDictionary"; DestName: "README.md"; Flags: ignoreversion
Source: "{#Repo}\Models\README.md"; DestDir: "{app}\Models"; Flags: ignoreversion
Source: "{#Repo}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Repo}\assets\ids\README.md"; DestDir: "{app}\data\generated"; DestName: "IDS.md"; Flags: ignoreversion
Source: "{#Repo}\assets\names\README.md"; DestDir: "{app}\data\names"; Flags: ignoreversion
; 双键拼音随包辅助码表：墨奇码（MIT）与万象自然码（CC BY 4.0），以及说明与许可证原文。
; 程序首次运行会把 assets\auxiliary\*.tsv 播种到用户可写的
; {app}\InputSchemes\DoubleKeysPinyin\AuxiliaryCodes\（同名已有就不动），设置页的「辅助码方案」下拉里就能选到。
; 首右辅助码样本来源未确认，留在仓库 assets\auxiliary\samples\，不随包分发。
Source: "{#Repo}\assets\auxiliary\README.md"; DestDir: "{app}\assets\auxiliary"; Flags: ignoreversion
Source: "{#Repo}\assets\auxiliary\*.tsv"; DestDir: "{app}\assets\auxiliary"; Flags: ignoreversion
Source: "{#Repo}\assets\auxiliary\licenses\*"; DestDir: "{app}\assets\auxiliary\licenses"; Flags: ignoreversion
Source: "{#Repo}\assets\plates\README.md"; DestDir: "{app}\data\generated"; DestName: "PLATES.md"; Flags: ignoreversion
Source: "{#Repo}\assets\sample\dict.tsv";        DestDir: "{app}\assets\sample"; Flags: ignoreversion
; 形码方案（五笔 86）：码表 / 一级简码 / 字根字体随版本更新；config.toml 与 use_input_scheme.cfg 只在没有时铺一份（保住用户选项）。
; 码表取自极点五笔社区词库（KyleBing/rime-wubi86-jidian，MIT）：NOTICE.md 与 LICENSE-wubi86-jidian.txt 必须跟 table.tsv 同目录分发。
Source: "{#Repo}\InputSchemes\ShapeCode\wubi\*"; DestDir: "{app}\InputSchemes\ShapeCode\wubi"; Excludes: "config.toml"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist
Source: "{#Repo}\InputSchemes\ShapeCode\wubi\config.toml"; DestDir: "{app}\InputSchemes\ShapeCode\wubi"; Flags: onlyifdoesntexist
; 字根字体（键位映射参考用）：会装到 {app}\InputSchemes\ShapeCode\wubi\zigen.ttf，
; 程序按文件私有加载，不装系统字体；漏了它别的机器上字根会退回普通汉字。OFL.txt 是字体的许可证，必须同目录。
Source: "{#Repo}\InputSchemes\ShapeCode\wubi\zigen.ttf";   DestDir: "{app}\InputSchemes\ShapeCode\wubi"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Repo}\InputSchemes\ShapeCode\wubi\roots_pua.tsv"; DestDir: "{app}\InputSchemes\ShapeCode\wubi"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Repo}\InputSchemes\ShapeCode\wubi\OFL.txt";     DestDir: "{app}\InputSchemes\ShapeCode\wubi"; Flags: ignoreversion skipifsourcedoesntexist
; 仓颉五代：主码表 / 尾锚 / 短语 / 方案文件随版本覆盖；config.toml 只在没有时铺一份（保住用户选项，与 wubi/config.toml 独立）；
; NOTICE.md 与两份上游许可全文必须同目录分发。
Source: "{#Repo}\InputSchemes\ShapeCode\cangjie\*"; DestDir: "{app}\InputSchemes\ShapeCode\cangjie"; Excludes: "config.toml"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist
Source: "{#Repo}\InputSchemes\ShapeCode\cangjie\config.toml"; DestDir: "{app}\InputSchemes\ShapeCode\cangjie"; Flags: onlyifdoesntexist
; 声笔输入：分组配置只在没有时铺一份；子方案飞单 / 飞天随版本更新。作者授权见各自 NOTICE.md 与 assets\lexicon\SHENGBI.md。
Source: "{#Repo}\InputSchemes\ShapeCode\shengbi\*"; DestDir: "{app}\InputSchemes\ShapeCode\shengbi"; Excludes: "config.toml"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist
Source: "{#Repo}\InputSchemes\ShapeCode\shengbi\config.toml"; DestDir: "{app}\InputSchemes\ShapeCode\shengbi"; Flags: onlyifdoesntexist
; 根 use_input_scheme.cfg 只记当前顶层形码方案；只在没有时铺一份，保住用户选择。
Source: "{#Repo}\InputSchemes\ShapeCode\use_input_scheme.cfg"; DestDir: "{app}\InputSchemes\ShapeCode"; Flags: onlyifdoesntexist
; 悬浮状态条的图标按钮：排布表与 icons\ 装在 data\ 下，Server 按 exe 位置读 {app}\data\icons-arrangement.cfg
Source: "{#Repo}\apps\windows\server\src\ui\status\icons-arrangement.cfg"; DestDir: "{app}\data"; Flags: ignoreversion
Source: "{#Repo}\apps\windows\server\src\ui\status\icons\*.svg";           DestDir: "{app}\data\icons"; Flags: ignoreversion
; 车牌对照表：生成到 data/generated/plates.qj，安装到 {app}\data\plates.qj（Server 按 exe 位置读）
Source: "{#Repo}\data\generated\plates.qj"; DestDir: "{app}\data"; Flags: ignoreversion skipifsourcedoesntexist
; 英文误拼表：生成到 data/generated/english-typos.tsv，装到 {app}\data\generated\（Server 启动时读）
Source: "{#Repo}\data\generated\english-typos.tsv"; DestDir: "{app}\data\generated"; Flags: ignoreversion skipifsourcedoesntexist
; 中文音节纠错表（Server 启动时读）：data\proofreading\ 整个目录装到 {app}\data\proofreading\
Source: "{#Repo}\data\proofreading\*"; DestDir: "{app}\data\proofreading"; Flags: ignoreversion recursesubdirs createallsubdirs
; 取名数据：姓氏 / 名字 TSV 装到 {app}\data\（Server 启动时读，V 模式 # 取名用）
Source: "{#Repo}\assets\names\*.tsv"; DestDir: "{app}\data"; Flags: ignoreversion
; —— 用户可写的缺省配置：智能符号规则 ——
; 装到 %APPDATA%\CloudIME\intelligent-symbol.json（Server / 设置页都从这儿读）；onlyifdoesntexist：
; 用户改过或删掉的升级时不碰，缺文件时设置页「修改配置」按钮还会按内置模板补一份。
Source: "{#Repo}\assets\defaults\intelligent-symbol.json"; DestDir: "{userappdata}\CloudIME"; Flags: onlyifdoesntexist
; —— Server 放最后：它一落地，旧版 DLL 就能把它拉起来并占住数据文件（见文件头）——
Source: "{#Repo}\target\release\cloudime-server.exe";   DestDir: "{app}"; Flags: ignoreversion
Source: "{#Repo}\target\installer\onnxruntime\onnxruntime.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Repo}\target\installer\onnxruntime\onnxruntime_providers_shared.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Repo}\target\installer\onnxruntime\onnxruntime-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#Repo}\target\installer\onnxruntime\onnxruntime-ThirdPartyNotices.txt"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
; 只读 MCP Server：给外部 AI 客户端按需拉起，不注册服务、不开机启动。
Source: "{#Repo}\target\release\cloudime-mcp-server.exe"; DestDir: "{app}"; Flags: ignoreversion
; MCP Client sidecar：由 Server 在第一次 cloudime.mcp.* 调用时懒启动，同样不注册服务、不开机启动。
Source: "{#Repo}\target\release\cloudime-mcp-client.exe"; DestDir: "{app}"; Flags: ignoreversion

[Dirs]
; 双键拼音方案目录：**安装目录**下的 `InputSchemes\`（里面是各方案的 .toml / .ini 与 AuxiliaryCodes\ 辅助码表）。
; 用户在设置页要能改方案文件、程序要能写 use_input_scheme.cfg 与首次运行样例 / 播种辅助码表，所以 [Run] ①.8 会给它授
; 「普通用户可写」。目录先建出来；随包不放方案文件（样例由程序首次运行写出），辅助码表源文件装在 assets\auxiliary\。
Name: "{app}\InputSchemes"
; 脚本目录由模板文件铺出来（Scripts\template.lua）；每个脚本自己带 shared / layouts / dlls / saved。
; [Run] ①.7 已经把整个 Scripts\ 递归授给普通用户可写。

[Registry]
; 安装目录：DLL 在系统目录时靠它找 Server。64 位与 32 位（WOW6432Node）各一份，32 位 DLL 才读得到。
Root: HKLM; Subkey: "Software\CloudIME"; ValueType: string; ValueName: "InstallDir"; ValueData: "{app}"; Flags: uninsdeletevalue
Root: HKLM32; Subkey: "Software\CloudIME"; ValueType: string; ValueName: "InstallDir"; ValueData: "{app}"; Flags: uninsdeletevalue
; 可选安装的更纱黑体 UI SC：字体登记（64 / 32 位注册表视图）与本次安装标记。
Root: HKLM; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC (TrueType)"; ValueData: "sarasa-ui-sc-regular.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM32; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC (TrueType)"; ValueData: "sarasa-ui-sc-regular.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC Bold (TrueType)"; ValueData: "sarasa-ui-sc-bold.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM32; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC Bold (TrueType)"; ValueData: "sarasa-ui-sc-bold.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC Italic (TrueType)"; ValueData: "sarasa-ui-sc-italic.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM32; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC Italic (TrueType)"; ValueData: "sarasa-ui-sc-italic.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC Bold Italic (TrueType)"; ValueData: "sarasa-ui-sc-bolditalic.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM32; Subkey: "SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"; ValueType: string; ValueName: "更纱黑体 UI SC Bold Italic (TrueType)"; ValueData: "sarasa-ui-sc-bolditalic.ttf"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue
Root: HKLM; Subkey: "Software\CloudIME"; ValueType: string; ValueName: "SarasaFont"; ValueData: "1"; Tasks: sarasa; Check: ShouldInstallSarasaFont; Flags: uninsdeletevalue

[Icons]
Name: "{group}\云朵输入法 设置"; Filename: "{app}\cloudime-settings.exe"; IconFilename: "{app}\cloudime.ico"
Name: "{group}\云朵输入法 卸载"; Filename: "{uninstallexe}"
; 登录自启：登录时 Explorer 走 ShellExecute 拉起本快捷方式 → AppInfo 授予 uiAccess，候选窗才能盖过商店 / 任务栏搜索。
; 用 {commonstartup}（所有用户「启动」文件夹）而非 {userstartup}：本安装器是 admin 机器级安装，
; admin 模式下写每用户区会落到「谁提权就写谁」的 profile（Inno 会告警且可能不是目标用户）；
; 机器级「启动」项对每个登录用户都在其会话里由该用户的 Explorer 拉起，仍是 per-user 运行、仍授予 uiAccess。
; （计划任务直接拉起拿不到 uiAccess，故不用 schtasks。）
Name: "{commonstartup}\云朵 Server"; Filename: "{app}\cloudime-server.exe"; WorkingDir: "{app}"; IconFilename: "{app}\cloudime.ico"

[Run]
; ① UWP/AppContainer 应用要能读安装目录才能加载 DLL（*S-1-15-2-1 = ALL APPLICATION PACKAGES，按 SID 与语言无关）。
Filename: "{sys}\icacls.exe"; Parameters: """{app}"" /grant *S-1-15-2-1:(OI)(CI)RX /T /C /Q"; \
  Flags: runhidden waituntilterminated; StatusMsg: "配置应用容器权限…"
; ①.5 词库目录对普通用户可写：导入 / 删除词库要走这里（Program Files 默认只有管理员能写）。S-1-5-32-545 = BUILTIN\Users。
Filename: "{sys}\icacls.exe"; Parameters: """{app}\WordBank"" /grant *S-1-5-32-545:(OI)(CI)M /T /C /Q"; \
  Flags: runhidden waituntilterminated; StatusMsg: "配置词库目录权限…"
; ①.6 短语目录对普通用户可写：「设置 → 短语」页的增删改要写 Phrases\Phrase.db（同样在 Program Files 下）。
Filename: "{sys}\icacls.exe"; Parameters: """{app}\Phrases"" /grant *S-1-5-32-545:(OI)(CI)M /T /C /Q"; \
  Flags: runhidden waituntilterminated; StatusMsg: "配置短语目录权限…"
; ①.7 脚本目录对普通用户可写：「设置 → 脚本」页的新建 / 编辑 / 删除都要写 Scripts\（同样在 Program Files 下）。
Filename: "{sys}\icacls.exe"; Parameters: """{app}\Scripts"" /grant *S-1-5-32-545:(OI)(CI)M /T /C /Q"; \
  Flags: runhidden waituntilterminated; StatusMsg: "配置脚本目录权限…"
; ①.8 双键拼音方案目录对普通用户可写：设置页要在这里改方案文件、写 use_input_scheme.cfg、
;     首次运行还要写出内置样例、放辅助码表（同样在 Program Files 下）。
Filename: "{sys}\icacls.exe"; Parameters: """{app}\InputSchemes"" /grant *S-1-5-32-545:(OI)(CI)M /T /C /Q"; \
  Flags: runhidden waituntilterminated; StatusMsg: "配置方案目录权限…"
; ② 注册文本服务（写 HKCR + 图标到 %ProgramData%\CloudIME\cloudime.ico）。注册的是本版本的 DLL，
;    InprocServer32 指向新文件；旧版本的 DLL **不能** regsvr32 /u（那会把整个 CLSID 注销掉）。
;    完整安装注册系统副本；推荐安装注册 {app} 副本。
#if SystemDeploy
Filename: "{sys}\regsvr32.exe"; Parameters: "/s ""{app}\{#TsfDll}"""; Tasks: not full; \
  Flags: runhidden waituntilterminated; StatusMsg: "注册输入法…"
#else
Filename: "{sys}\regsvr32.exe"; Parameters: "/s ""{app}\{#TsfDll}"""; \
  Flags: runhidden waituntilterminated; StatusMsg: "注册输入法…"
#endif
; 32 位那份用 SysWOW64 里的 32 位 regsvr32 注册，InprocServer32 才落到 WOW6432Node 下给 32 位进程用。
#if SystemDeploy
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/s ""{app}\{#TsfDll32}"""; Tasks: not full; \
  Flags: runhidden waituntilterminated; StatusMsg: "注册输入法（32 位）…"
#else
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/s ""{app}\{#TsfDll32}"""; \
  Flags: runhidden waituntilterminated; StatusMsg: "注册输入法（32 位）…"
#endif
#if SystemDeploy
Filename: "{sys}\regsvr32.exe"; Parameters: "/s ""{sys}\IME\CloudIME\{#TsfDll}"""; Tasks: full; \
  Flags: runhidden waituntilterminated; StatusMsg: "注册输入法（系统目录）…"
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/s ""{syswow64}\IME\CloudIME\{#TsfDll32}"""; Tasks: full; \
  Flags: runhidden waituntilterminated; StatusMsg: "注册输入法（系统目录，32 位）…"
#endif
; ④ 装完立即起一次 Server 见 [Code] 的 StartServerOnce：装完（ssPostInstall）先无条件起一次，
;    完成页点 Finish 再试一次（已经起过就不重复）。uiAccess=true 的 exe 不能用
;    CreateProcess / runasoriginaluser 拉起（报 740），必须走 ShellExecute（等同双击），
;    所以不能用 [Run] 条目，只能在 [Code] 里 ShellExecAsOriginalUser。
; ⑤ 完成页的三个可选项：阅读键位引导与帮助手册默认勾选、打开设置默认不勾选。
;    都以原（非提升）用户身份打开，别让文档编辑器或设置程序以管理员身份运行。
Filename: "{app}\assets\documents\Guidance\guidance.md"; Description: "阅读键位引导"; \
  Flags: postinstall shellexec nowait skipifsilent runasoriginaluser
Filename: "{app}\assets\documents\tutorial.md"; Description: "查看帮助手册"; \
  Flags: postinstall shellexec nowait skipifsilent runasoriginaluser
Filename: "{app}\cloudime-settings.exe"; Description: "打开设置"; WorkingDir: "{app}"; \
  Flags: postinstall nowait skipifsilent runasoriginaluser unchecked

[UninstallRun]
; 反向：先删登录任务、杀 Server / 设置程序、反注册 DLL，Inno 再删文件（DLL 若仍被占用，重启后删）。
Filename: "{sys}\schtasks.exe"; Parameters: "/delete /tn ""CloudIME Server"" /f"; \
  Flags: runhidden; RunOnceId: "DelLogonTask"
Filename: "{sys}\taskkill.exe"; Parameters: "/im cloudime-server.exe /f"; \
  Flags: runhidden; RunOnceId: "KillServer"
Filename: "{sys}\taskkill.exe"; Parameters: "/im cloudime-settings.exe /f"; \
  Flags: runhidden; RunOnceId: "KillSettings"
#if SystemDeploy
Filename: "{sys}\regsvr32.exe"; Parameters: "/u /s ""{app}\{#TsfDll}"""; Tasks: not full; \
  Flags: runhidden; RunOnceId: "UnregDll"
#else
Filename: "{sys}\regsvr32.exe"; Parameters: "/u /s ""{app}\{#TsfDll}"""; \
  Flags: runhidden; RunOnceId: "UnregDll"
#endif
#if SystemDeploy
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/u /s ""{app}\{#TsfDll32}"""; Tasks: not full; \
  Flags: runhidden; RunOnceId: "UnregDll32"
#else
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/u /s ""{app}\{#TsfDll32}"""; \
  Flags: runhidden; RunOnceId: "UnregDll32"
#endif
#if SystemDeploy
Filename: "{sys}\regsvr32.exe"; Parameters: "/u /s ""{sys}\IME\CloudIME\{#TsfDll}"""; Tasks: full; \
  Flags: runhidden; RunOnceId: "UnregSystemDll"
Filename: "{syswow64}\regsvr32.exe"; Parameters: "/u /s ""{syswow64}\IME\CloudIME\{#TsfDll32}"""; Tasks: full; \
  Flags: runhidden; RunOnceId: "UnregSystemDll32"
#endif

[InstallDelete]
; 早期云朵版本（含改名前后用过的开始菜单目录名）与登录自启快捷方式都清掉，免得新旧两份并存（两条状态条、两个 Server）。卸载新版时会自动清掉新目录。
Type: filesandordirs; Name: "{commonprograms}\云朵输入法"
Type: filesandordirs; Name: "{userprograms}\云朵输入法"
Type: files; Name: "{commonstartup}\CloudIME Server.lnk"
; 更早版本装在当前用户「启动」文件夹里的自启快捷方式：与机器级那份并存会起两个 Server（两条状态条）。
Type: files; Name: "{userstartup}\CloudIME Server.lnk"
; 两个快捷方式都改过名（原「设置 云朵输入法」「卸载 云朵输入法」）：升级时删掉旧的，免得开始菜单里留两份。
Type: files; Name: "{commonprograms}\CloudIME\设置 云朵输入法.lnk"
Type: files; Name: "{userprograms}\CloudIME\设置 云朵输入法.lnk"
Type: files; Name: "{commonprograms}\CloudIME\卸载 云朵输入法.lnk"
Type: files; Name: "{userprograms}\CloudIME\卸载 云朵输入法.lnk"
; 更早版本把模型装在 data\model\（三件套或单个 model.qjm）：现在搬到 Models\，旧目录整棵清掉，免得多占几十 MB。
Type: filesandordirs; Name: "{app}\data\model"
; 知意与基本模型统一搬到 Models\：旧的 Model\ 与 data\local_models\ 都整棵删掉。
Type: filesandordirs; Name: "{app}\Model"
Type: filesandordirs; Name: "{app}\data\local_models"
; 安装包不再带 tongbian 备选模型与西 / 日词典：升级时清掉旧版本随包的那几份。
; （用户自己放在同名位置的文件也会被清掉。）
Type: files; Name: "{app}\Models\hanzhang-tongbian-small.qjm"
Type: files; Name: "{app}\LocalDictionary\glossary-es.db"
Type: files; Name: "{app}\LocalDictionary\glossary-ja.db"
; 0.0.1 开发版的随包码表旧位置
Type: filesandordirs; Name: "{app}\codes"
; 词库搬进 WordBank\ 之前的旧位置（主词库与领域词库）
Type: files; Name: "{app}\data\generated\dict.qj"
Type: filesandordirs; Name: "{app}\data\generated\dicts"
; 词库启用清单 List.dat 已取消：升级时清掉旧版留下的那份
Type: files; Name: "{app}\WordBank\List.dat"
; 文档搬到 assets\documents\ 后，清掉旧版放在安装目录根部的这两份
Type: files; Name: "{app}\tutorial.md"
Type: files; Name: "{app}\thanks.md"

[UninstallDelete]
; 历次升级留下的旧版本 DLL（正常在升级时就删了；仍被占用的会留到这里）。
Type: files; Name: "{app}\cloudime_tsf-*.dll"
Type: files; Name: "{app}\cloudime-server.old-*.exe"
; 用户导入的词库、生成数据这类不在卸载记录里的文件：整目录清掉。
; 仍被应用加载着的 DLL 删不掉，由 [Code] 的 RetireLockedDlls 登记到重启后删。
Type: filesandordirs; Name: "{app}"
; 完整安装的系统目录副本：反注册由 [UninstallRun] 做，这里删文件与空目录。
Type: filesandordirs; Name: "{sys}\IME\CloudIME"
Type: filesandordirs; Name: "{syswow64}\IME\CloudIME"
; 用户数据：配置、短语（Phrase.db）、学习数据都在 %APPDATA%\CloudIME，日志在 %LOCALAPPDATA%\CloudIME。
; 卸载时一并删除，重装不会恢复；只想留着数据的话把这两条注释掉。
; 这里是机器级安装（PrivilegesRequired=admin），{userappdata} / {localappdata} 指**运行卸载程序的那个用户**
; （也就是本机编译 / 使用输入法的人，UAC 提权不换用户）；同一台机器上其他账户的数据要各自删除。
; ISCC 会为这几条 per-user 路径报 UsedUserAreasWarning，属预期。
Type: filesandordirs; Name: "{userappdata}\CloudIME"
Type: filesandordirs; Name: "{localappdata}\CloudIME"
; 语言栏 / 输入法图标：regsvr32 反注册时 DLL 自己已经删了 cloudime.ico，这里把空目录也清掉。
Type: filesandordirs; Name: "{commonappdata}\CloudIME"

[Code]
var
  { 卸载时是否有输入法 DLL 因为还被应用占用而登记成了「重启后删除」。 }
  RestartNeededForDlls: Boolean;
  { 本次是否选了「完整安装」；以及安装前注册表里上一次的选择。 }
  FullInstall: Boolean;
  PreviousSystemDeploy: Boolean;
  { 本次是否需要安装更纱黑体字体。 }
  InstallSarasa: Boolean;

function CreateMutex(Attributes: Longint; InitialOwner: BOOL; Name: String): THandle;
  external 'CreateMutexW@kernel32.dll stdcall';

function AddFontResourceW(FileName: String): Integer;
  external 'AddFontResourceW@gdi32.dll stdcall';

function RemoveFontResourceW(FileName: String): Integer;
  external 'RemoveFontResourceW@gdi32.dll stdcall';

{ 安装 / 卸载期间持有的互斥体，名字与 tsf 的 launch.rs 一致；句柄不关，进程退出时系统收回。 }
procedure HoldInstallerMutex;
begin
  if CreateMutex(0, False, 'Global\CloudIMEInstaller') = 0 then
    Log('建安装互斥体失败');
end;

function InitializeSetup: Boolean;
begin
  HoldInstallerMutex;
  Result := True;
end;

function InitializeUninstall: Boolean;
begin
  HoldInstallerMutex;
  Result := True;
end;

{ 运行中的 exe 不能覆盖但能改名：改成 cloudime-server.old-<随机>.exe 腾出名字，旧版 DLL 就拉不起它（见文件头）。
  装完由 DeleteStaleFiles 删掉。 }
procedure RetireServerExe;
var
  Path: String;
begin
  Path := ExpandConstant('{app}\cloudime-server.exe');
  if FileExists(Path) then
    if not RenameFile(Path, ExpandConstant('{app}\cloudime-server.old-') + IntToStr(Random(1000000)) + '.exe') then
      Log('改名旧 Server 失败: ' + Path);
end;

{ [Code] 里的文件操作不经过 Inno 的 64 位感知：Setup 是 32 位进程，直接用 sys 常量会被文件系统
  重定向到 SysWOW64，看不到真实的 System32。真实（64 位）System32 一律用 sysnative 常量。
  注意注册表里的路径字符串由 regsvr32 写成 C:\Windows\System32\...，比对时仍用 sys。 }
function SysDir64: String;
begin
  Result := ExpandConstant('{sysnative}');
end;

procedure KillProcess(const Image: String);
var
  ResultCode: Integer;
begin
  Exec(SysDir64 + '\taskkill.exe', '/im ' + Image + ' /f', '',
    SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

{ 同版本重装（开发期反复装）：目标文件名与已加载的 DLL 撞名，覆盖不了但 Windows 允许改名，
  先把它改成 <原名>.old-<随机>.dll 腾出名字，装完由 DeleteStaleDlls 删掉 / 登记重启后删。 }
procedure RetireLoadedDllIn(const Dir, Name: String);
var
  Path, Retired: String;
begin
  Path := Dir + '\' + Name;
  if FileExists(Path) then
  begin
    Retired := Path + '.old-' + IntToStr(Random(1000000)) + '.dll';
    if not RenameFile(Path, Retired) then
      Log('改名旧 DLL 失败: ' + Path);
  end;
end;

procedure RetireLoadedDll(const Name: String);
begin
  RetireLoadedDllIn(ExpandConstant('{app}'), Name);
end;

procedure RegisterDll(const RegSvr, Dll: String);
var
  ResultCode: Integer;
begin
  Exec(RegSvr, '/s "' + Dll + '"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

procedure UnregisterDll(const RegSvr, Dll: String);
var
  ResultCode: Integer;
begin
  if FileExists(Dll) then
    Exec(RegSvr, '/u /s "' + Dll + '"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

procedure RemoveDll(const Path: String);
begin
  if FileExists(Path) then
    if not DeleteFile(Path) then
      RestartReplace(Path, '');
end;

function ReadSystemDeploy: Boolean;
var
  Value: Cardinal;
begin
  Result := False;
  if RegQueryDWordValue(HKEY_LOCAL_MACHINE, 'Software\CloudIME', 'SystemDeploy', Value) then
    Result := Value <> 0;
end;

{ 完整 -> 推荐：反注册并删掉系统目录副本；被占用就登记重启后删。 }
procedure RemoveSystemDeploy;
var
  Dir64, Dir32, Dll64, Dll32: String;
begin
  Dir64 := SysDir64 + '\IME\CloudIME';
  Dir32 := ExpandConstant('{syswow64}\IME\CloudIME');
  Dll64 := Dir64 + '\{#TsfDll}';
  Dll32 := Dir32 + '\{#TsfDll32}';
  UnregisterDll(SysDir64 + '\regsvr32.exe', Dll64);
  UnregisterDll(ExpandConstant('{syswow64}\regsvr32.exe'), Dll32);
  RemoveDll(Dll64);
  RemoveDll(Dll32);
  RemoveDir(Dir64);
  RemoveDir(Dir32);
end;

function InprocServerIs(const Key, Expected: String): Boolean;
var
  Value: String;
begin
  Result := RegQueryStringValue(HKEY_CLASSES_ROOT, Key, '', Value) and
    (CompareText(Value, Expected) = 0);
end;

{ 完整安装注册完系统副本后校验 InprocServer32；没指过去就退回安装目录里的副本。 }
function SystemRegistrationPointsToSystem: Boolean;
begin
  Result :=
    InprocServerIs('CLSID\{50020AC6-80FE-4709-BC25-A173B14A6E7F}\InprocServer32',
      ExpandConstant('{sys}\IME\CloudIME\{#TsfDll}')) and
    InprocServerIs('WOW6432Node\CLSID\{50020AC6-80FE-4709-BC25-A173B14A6E7F}\InprocServer32',
      ExpandConstant('{syswow64}\IME\CloudIME\{#TsfDll32}'));
end;

{ 目标机器是否已有更纱黑体 UI SC（系统或用户字体）；已有时勾选安装任务也不覆盖用户现有字体。 }
function SarasaFontAlreadyInstalled: Boolean;
var
  Value: String;
begin
  Result := False;
  if RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts',
      '更纱黑体 UI SC (TrueType)', Value) then
    Result := True
  else if RegQueryStringValue(HKEY_LOCAL_MACHINE, 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts',
      'Sarasa UI SC (TrueType)', Value) then
    Result := True
  else if RegQueryStringValue(HKEY_CURRENT_USER, 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts',
      '更纱黑体 UI SC (TrueType)', Value) then
    Result := True
  else if RegQueryStringValue(HKEY_CURRENT_USER, 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts',
      'Sarasa UI SC (TrueType)', Value) then
    Result := True
  else if FileExists(ExpandConstant('{win}\Fonts\sarasa-ui-sc-regular.ttf')) then
    Result := True
  else if FileExists(ExpandConstant('{localappdata}\Microsoft\Windows\Fonts\sarasa-ui-sc-regular.ttf')) then
    Result := True;
end;

function ShouldInstallSarasaFont: Boolean;
begin
  Result := InstallSarasa;
end;

{ 覆盖前先结束 Server 与设置程序（只有这两个 exe 要覆盖；DLL 按版本并排装，不用关应用）。
  没在跑时 taskkill 返回非 0，忽略。 }
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  FullInstall := WizardIsTaskSelected('full');
  PreviousSystemDeploy := ReadSystemDeploy;
  InstallSarasa := WizardIsTaskSelected('sarasa') and (not SarasaFontAlreadyInstalled);
  if WizardIsTaskSelected('sarasa') and (not InstallSarasa) then
    Log('检测到已安装更纱黑体 UI SC，跳过字体安装');
  RetireServerExe;
  KillProcess('cloudime-server.exe');
  KillProcess('cloudime-mcp-client.exe');
  KillProcess('cloudime-settings.exe');
  RetireLoadedDll('{#TsfDll}');
  RetireLoadedDll('{#TsfDll32}');
  if FullInstall then
  begin
    { 完整安装：旧系统副本也改名让路，[Files] 再落新的。 }
    RetireLoadedDllIn(SysDir64 + '\IME\CloudIME', '{#TsfDll}');
    RetireLoadedDllIn(ExpandConstant('{syswow64}\IME\CloudIME'), '{#TsfDll32}');
  end
  else if PreviousSystemDeploy then
  begin
    { 完整 -> 推荐：反注册并清掉系统副本。 }
    RemoveSystemDeploy;
  end;
  Result := '';
end;

{ 清掉旧版本建的「登录自启」计划任务（现在改用「启动」文件夹快捷方式，见 [Icons]）。
  计划任务直接拉起 Server 拿不到 uiAccess，升级安装时删掉它，免得它在登录时抢先以非 uiAccess 方式
  起 Server 并占住命名管道，让快捷方式那份起不来。没有旧任务时 schtasks 返回非 0，忽略即可。 }
procedure DeleteLegacyLogonTask;
var
  ResultCode: Integer;
begin
  Exec('schtasks.exe', '/delete /tn "CloudIME Server" /f', '',
    SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

{ 删掉改名腾位的旧 Server；删不掉的登记成重启后删。 }
procedure DeleteRetiredServers;
var
  Dir, Path: String;
  Found: TFindRec;
begin
  Dir := ExpandConstant('{app}');
  if FindFirst(Dir + '\cloudime-server.old-*.exe', Found) then
  begin
    try
      repeat
        Path := Dir + '\' + Found.Name;
        if not DeleteFile(Path) then
          RestartReplace(Path, '');
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
  end;
end;

{ 删掉旧版本的 DLL（含没带版本号的最早那份）。仍被某个应用加载着的删不掉，登记成重启后删：
  那些应用重启前继续用旧 DLL，Server 两个版本都服务。 }
procedure DeleteStaleDllsIn(const Dir: String);
var
  Path: String;
  Found: TFindRec;
begin
  if FindFirst(Dir + '\cloudime_tsf*.dll', Found) then
  begin
    try
      repeat
        if (CompareText(Found.Name, '{#TsfDll}') <> 0) and (CompareText(Found.Name, '{#TsfDll32}') <> 0) then
        begin
          Path := Dir + '\' + Found.Name;
          if not DeleteFile(Path) then
            RestartReplace(Path, '');
        end;
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
  end;
end;

{ 删掉旧版本的 DLL（含没带版本号的最早那份）。仍被某个应用加载着的删不掉，登记成重启后删：
  那些应用重启前继续用旧 DLL，Server 两个版本都服务。完整安装时系统目录副本也一并清。 }
procedure DeleteStaleDlls;
begin
  DeleteStaleDllsIn(ExpandConstant('{app}'));
  if FullInstall then
  begin
    DeleteStaleDllsIn(SysDir64 + '\IME\CloudIME');
    DeleteStaleDllsIn(ExpandConstant('{syswow64}\IME\CloudIME'));
  end;
end;

var
  ServerStarted: Boolean;

{ 以原（非提升）用户身份 ShellExecute 起一次 Server（等同双击）。uiAccess=true 的 exe 不能用
  CreateProcess / runasoriginaluser 拉起（报 740），AppInfo 只在 ShellExecute 时才授予 uiAccess 高 z-band 权限。
  装完（ssPostInstall）与完成页点 Finish 都会调，第二次是空操作——避免起出两个 Server。 }
procedure StartServerOnce;
var
  ErrorCode: Integer;
begin
  if ServerStarted then
    exit;
  ServerStarted := True;
  if not ShellExecAsOriginalUser(
      '', ExpandConstant('{app}\cloudime-server.exe'), '', '',
      SW_SHOWNORMAL, ewNoWait, ErrorCode) then
    Log('启动 Server 失败（错误码 ' + IntToStr(ErrorCode) + '）：登录时会由自启快捷方式拉起。');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    DeleteLegacyLogonTask;
    DeleteStaleDlls;
    DeleteRetiredServers;
    { 记账：完整安装校验 InprocServer32 是否真指向系统副本；没指过去就退回安装目录里的副本并写 0。 }
    if FullInstall then
    begin
      if SystemRegistrationPointsToSystem then
        RegWriteDWordValue(HKEY_LOCAL_MACHINE, 'Software\CloudIME', 'SystemDeploy', 1)
      else
      begin
        Log('系统目录注册未生效，退回 {app} 副本（CS2 兼容未生效）');
        RegisterDll(SysDir64 + '\regsvr32.exe', ExpandConstant('{app}\{#TsfDll}'));
        RegisterDll(ExpandConstant('{syswow64}\regsvr32.exe'), ExpandConstant('{app}\{#TsfDll32}'));
        RegWriteDWordValue(HKEY_LOCAL_MACHINE, 'Software\CloudIME', 'SystemDeploy', 0);
        RemoveSystemDeploy;
      end;
    end
    else
      RegWriteDWordValue(HKEY_LOCAL_MACHINE, 'Software\CloudIME', 'SystemDeploy', 0);
    if InstallSarasa then
    begin
      AddFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-regular.ttf'));
      AddFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-bold.ttf'));
      AddFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-italic.ttf'));
      AddFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-bolditalic.ttf'));
      SendBroadcastMessage($001D, 0, 0);
    end;
    { 覆盖安装时安装前会先杀掉 Server（PrepareToInstall），完成页那步又可能被静默安装 / 提前关窗跳过，
      所以文件一落位就先无条件起一次，保证装完立刻能用。 }
    StartServerOnce;
  end;
end;

{ 卸载时输入法 DLL 还被加载在每个用过输入法的进程里（连 explorer.exe 都在内），文件锁着删不掉：
  删不掉的用 RestartReplace 登记到重启后由系统删除（就是 MoveFileEx 的 DELAY_UNTIL_REBOOT），
  返回是否需要提示用户重启。不先做这一步的话，[UninstallDelete] 只会删失败、文件一直留在安装目录。 }
function RetireLockedDllsIn(const Dir: String): Boolean;
var
  Path: String;
  Found: TFindRec;
begin
  Result := False;
  if FindFirst(Dir + '\cloudime_tsf*.dll', Found) then
  begin
    try
      repeat
        Path := Dir + '\' + Found.Name;
        if not DeleteFile(Path) then
        begin
          Log('输入法模块仍被占用，登记到重启后删除: ' + Path);
          RestartReplace(Path, '');
          Result := True;
        end;
      until not FindNext(Found);
    finally
      FindClose(Found);
    end;
  end;
end;

{ 卸载时输入法 DLL 还被加载在每个用过输入法的进程里（连 explorer.exe 都在内），文件锁着删不掉：
  删不掉的用 RestartReplace 登记到重启后由系统删除（就是 MoveFileEx 的 DELAY_UNTIL_REBOOT），
  返回是否需要提示用户重启。完整安装时系统目录副本也要处理。 }
function RetireLockedDlls: Boolean;
begin
  Result := RetireLockedDllsIn(ExpandConstant('{app}'));
  if ReadSystemDeploy then
  begin
    if RetireLockedDllsIn(SysDir64 + '\IME\CloudIME') then
      Result := True;
    if RetireLockedDllsIn(ExpandConstant('{syswow64}\IME\CloudIME')) then
      Result := True;
  end;
end;

{ 卸载：改名旧 Server（[UninstallRun] 的 taskkill 与 regsvr32 /u 都排在后面，不能先把 DLL 删掉，
  否则反注册找不到文件）；文件都处理完再登记占用中的 DLL，最后提示重启。 }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  SarasaMarker: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    RetireServerExe;
    if RegQueryStringValue(HKEY_LOCAL_MACHINE, 'Software\CloudIME', 'SarasaFont', SarasaMarker) and
        (SarasaMarker = '1') then
    begin
      RemoveFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-regular.ttf'));
      RemoveFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-bold.ttf'));
      RemoveFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-italic.ttf'));
      RemoveFontResourceW(ExpandConstant('{win}\Fonts\sarasa-ui-sc-bolditalic.ttf'));
      SendBroadcastMessage($001D, 0, 0);
    end;
  end
  else if CurUninstallStep = usPostUninstall then
  begin
    RestartNeededForDlls := RetireLockedDlls;
    { SystemDeploy 是 Code 里写的，没有 uninsdeletevalue；顺手把空的 Software\CloudIME 键也清掉。 }
    RegDeleteValue(HKEY_LOCAL_MACHINE, 'Software\CloudIME', 'SystemDeploy');
    RegDeleteKeyIfEmpty(HKEY_LOCAL_MACHINE, 'Software\CloudIME');
    RegDeleteValue(HKEY_LOCAL_MACHINE, 'Software\WOW6432Node\CloudIME', 'SystemDeploy');
    RegDeleteKeyIfEmpty(HKEY_LOCAL_MACHINE, 'Software\WOW6432Node\CloudIME');
  end
  else if CurUninstallStep = usDone then
  begin
    if RestartNeededForDlls and (not UninstallSilent) then
      MsgBox('输入法模块还在被其它程序占用，已安排在下次重启时删除。' + #13#10 +
             '请重启计算机以完成卸载。设置、短语与学习数据已经删除。',
             mbInformation, MB_OK);
  end;
end;

{ 装完在完成页点 Finish 后立即起一次 Server。
  uiAccess=true 的 exe 不能用 CreateProcess / runasoriginaluser 拉起（报 740），
  必须以原（非提升）用户身份 ShellExecute（等同双击），AppInfo 才会授予 uiAccess 高 z-band 权限。 }
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = wpFinished) and (not WizardSilent) then
    StartServerOnce;
end;
