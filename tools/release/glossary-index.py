#!/usr/bin/env python3
"""生成 / 校验云朵的释义表下载索引。

索引只钉青简词库仓库里已有的 Release，不复制数据文件：

  青简 qingjian-dicts/index.json
    -> 取 kind = glossary 的条目
    -> 读对应 Release 的 manifest.json（尺寸 / SHA-256）
    -> 写云朵 assets/glossary/index.json

用法：

  python tools/release/glossary-index.py
  python tools/release/glossary-index.py --languages de es
  python tools/release/glossary-index.py --check
"""

import argparse
import datetime
import json
import re
import sys
import urllib.error
import urllib.request

DEFAULT_INDEX = (
    "https://raw.githubusercontent.com/qingjian-team/qingjian-dicts/main/index.json"
)
DEFAULT_OUT = "assets/glossary/index.json"

GITEE_RELEASE = (
    "https://gitee.com/qingjian-team/qingjian-dicts/releases/download/{tag}/{name}"
)
GITHUB_RELEASE = (
    "https://github.com/qingjian-team/qingjian-dicts/releases/download/{tag}/{name}"
)
GITEE_MANIFEST = (
    "https://gitee.com/qingjian-team/qingjian-dicts/releases/download/{tag}/manifest.json"
)
GITHUB_MANIFEST = (
    "https://github.com/qingjian-team/qingjian-dicts/releases/download/{tag}/manifest.json"
)

# 设置页显示名；青简清单里叫「德语释义表」，云朵的「本地词典」统一叫词典。
NAMES = {
    "de": "德语词典",
    "es": "西语词典",
    "ja": "日语词典",
    "vi": "越南语词典",
}

SHA256 = re.compile(r"^[0-9a-f]{64}$")
ID = re.compile(r"^glossary-[a-z]{2,3}$")
INDEX_FORMAT = 1


def get_json(url):
    request = urllib.request.Request(url, headers={"User-Agent": "cloudime-glossary-index"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)


def first_manifest(tag):
    errors = []
    for url in (GITEE_MANIFEST.format(tag=tag), GITHUB_MANIFEST.format(tag=tag)):
        try:
            return get_json(url)
        except (urllib.error.URLError, urllib.error.HTTPError, json.JSONDecodeError) as error:
            errors.append(f"{url}: {error}")
    raise SystemExit("读不到 manifest：" + "; ".join(errors))


def entry_from(source, language):
    tag = source["tag"]
    manifest = first_manifest(tag)
    if manifest.get("tag") != tag:
        raise SystemExit(f"{tag}: manifest 的 tag 对不上：{manifest.get('tag')!r}")
    parts = manifest.get("parts") or []
    if len(parts) != 1:
        raise SystemExit(f"{tag}: 释义表应只有一块，实际 {len(parts)} 块")
    part = parts[0]
    archive = manifest.get("archive") or {}
    if archive.get("bytes") != part.get("bytes") or archive.get("sha256") != part.get("sha256"):
        raise SystemExit(f"{tag}: manifest 的整包与分块哈希不一致")
    name = part["name"]
    urls = [
        GITEE_RELEASE.format(tag=tag, name=name),
        GITHUB_RELEASE.format(tag=tag, name=name),
    ]
    author = (source.get("author") or {}).get("name", "")
    entry = {
        "id": source["id"],
        "name": NAMES.get(language, source.get("name", source["id"])),
        "language": language,
        "description": source.get("description", ""),
        "version": source.get("version", ""),
        "bytes": archive["bytes"],
        "sha256": archive["sha256"],
        "urls": urls,
        "license": source.get("license", ""),
        "author": author,
        "source": "https://github.com/qingjian-team/qingjian-dicts",
    }
    validate_entry(entry)
    return entry


def validate_entry(entry):
    if not ID.fullmatch(entry.get("id", "")):
        raise SystemExit(f"id 不合法：{entry.get('id')!r}")
    if not entry.get("name"):
        raise SystemExit(f"{entry['id']}: 缺少 name")
    if not entry.get("language"):
        raise SystemExit(f"{entry['id']}: 缺少 language")
    if not isinstance(entry.get("bytes"), int) or entry["bytes"] <= 0:
        raise SystemExit(f"{entry['id']}: bytes 不合法")
    if not SHA256.fullmatch(entry.get("sha256", "")):
        raise SystemExit(f"{entry['id']}: sha256 不合法")
    urls = entry.get("urls") or []
    if not urls or not all(url.startswith("https://") for url in urls):
        raise SystemExit(f"{entry['id']}: urls 必须是非空 HTTPS 列表")
    for key in ("license", "author", "source"):
        if not entry.get(key):
            raise SystemExit(f"{entry['id']}: 缺少 {key}")


def check(path):
    with open(path, encoding="utf-8") as file:
        index = json.load(file)
    if index.get("version") != INDEX_FORMAT:
        raise SystemExit(f"索引格式版本不是 {INDEX_FORMAT}")
    glossaries = index.get("glossaries") or []
    if not glossaries:
        raise SystemExit("索引里没有释义表")
    seen = set()
    for entry in glossaries:
        validate_entry(entry)
        if entry["id"] in seen:
            raise SystemExit(f"id 重复：{entry['id']}")
        seen.add(entry["id"])
    print(f"索引正常：{len(glossaries)} 张释义表")


def main():
    parser = argparse.ArgumentParser(description="生成云朵释义表下载索引")
    parser.add_argument("--index", default=DEFAULT_INDEX, help="青简词库仓库的 index.json")
    parser.add_argument("--out", default=DEFAULT_OUT, help="输出文件")
    parser.add_argument(
        "--languages",
        nargs="+",
        default=["de", "es", "ja", "vi"],
        help="要收进索引的语言代码（缺省 de es ja vi）",
    )
    parser.add_argument("--check", action="store_true", help="只校验已有索引")
    args = parser.parse_args()

    if args.check:
        check(args.out)
        return

    source = get_json(args.index)
    wanted = set(args.languages)
    entries = []
    for item in source.get("dicts", []):
        if item.get("kind") != "glossary" or item.get("language") not in wanted:
            continue
        entries.append(entry_from(item, item["language"]))
    if not entries:
        raise SystemExit("青简清单里没有要收的释义表")
    entries.sort(key=lambda entry: entry["language"])
    index = {
        "version": INDEX_FORMAT,
        "updated": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "glossaries": entries,
    }
    with open(args.out, "w", encoding="utf-8", newline="\n") as file:
        json.dump(index, file, ensure_ascii=False, indent=2)
        file.write("\n")
    print(f"已写入 {args.out}：{len(entries)} 张释义表")


if __name__ == "__main__":
    sys.exit(main())
