//! 编译时抓 git 构建标识（分支@短哈希 (日期)，工作区有改动短哈希后加 +）塞进 `CLOUDIME_BUILD`，
//! 「关于」页显示；拿不到就不设。
//! 版本号是 `-dev` 时再接短哈希塞进 `CLOUDIME_VERSION`（与安装包的版本一致，见 installer\build.ps1）。
//! 在 Windows 上编时把云朵输入法图标嵌进 exe（开始菜单 / 任务栏 / 搜索里显示的就是它）；
//! 设置窗口自己也用这份资源（`WindowIcon::Resource(1)`）。

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../../.git/HEAD");
    if let Some(build) = git_build() {
        println!("cargo:rustc-env=CLOUDIME_BUILD={build}");
    }
    println!("cargo:rustc-env=CLOUDIME_VERSION={}", dev_version());
    embed_icon();
}

/// 图标资源用 `rc.exe`（MSVC）编，只在 Windows 宿主上做；失败只警告，别让编译挂掉。
#[cfg(windows)]
fn embed_icon() {
    const ICON: &str = "../tsf/resources/cloudime.ico";
    println!("cargo:rerun-if-changed={ICON}");
    if let Err(error) = winresource::WindowsResource::new().set_icon(ICON).compile() {
        println!("cargo:warning=嵌入设置程序图标失败: {error}");
    }
}

#[cfg(not(windows))]
fn embed_icon() {}

/// `CARGO_PKG_VERSION`，`-dev` 结尾时接 `-<短哈希>`（脏版加 `+`）。
fn dev_version() -> String {
    let version = env!("CARGO_PKG_VERSION").to_owned();
    if !version.ends_with("-dev") {
        return version;
    }
    let Some(mut hash) = git(&["rev-parse", "--short", "HEAD"]) else {
        return version;
    };
    if git(&["status", "--porcelain"]).is_some() {
        hash.push('+');
    }
    format!("{version}-{hash}")
}

fn git_build() -> Option<String> {
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
    let mut hash = git(&["rev-parse", "--short", "HEAD"])?;
    if git(&["status", "--porcelain"]).is_some() {
        hash.push('+');
    }
    let date = git(&[
        "show",
        "-s",
        "--format=%cd",
        "--date=format:%Y-%m-%d",
        "HEAD",
    ])?;
    Some(format!("{branch}@{hash} ({date})"))
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}
