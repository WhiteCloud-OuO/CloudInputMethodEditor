# 可下载释义表索引

`index.json` 是「设置 → 翻译 → 下载其他词典」用的极小索引。云朵不镜像释义表文件，
只钉青简 `qingjian-dicts` Release 的地址、大小、SHA-256、许可与作者。

## 更新

青简发了新版释义表后，在仓库根目录跑：

```powershell
python tools/release/glossary-index.py
python tools/release/glossary-index.py --check
```

缺省收德语、西语、日语、越南语；要只收其中几门：

```powershell
python tools/release/glossary-index.py --languages de es
```

工具会读青简的 `index.json` 与各 Release 的 `manifest.json`，重写本目录的 `index.json`。

## 字段

- `id`：`glossary-<语言>`，同时决定安装后的文件名；
- `name` / `description`：设置页显示；
- `version`：显示「可更新」用；
- `bytes` / `sha256`：`.qjz` 的大小与哈希；
- `urls`：按顺序回退，目前 Gitee 在前、GitHub 在后；
- `license` / `author` / `source`：必须保留，设置页会显示。

客户端默认从 GitHub raw 读这个文件，失败回退 jsDelivr；本地缓存放
`%LOCALAPPDATA%\CloudIME\cache\glossary-index.json`。

## 许可

逐条看 `license` 字段；目前德语 / 西语 / 越南语是 GPL-3.0-or-later，日语 / 英语是 CC-BY-SA-4.0。
云朵只下载青简的原始 `.qj`，不转 `.db`、不重新翻译；署名与来源链接必须保留。
