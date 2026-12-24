//! 开发用的最小 TSF UI-less 宿主（Windows only）。

#[cfg(windows)]
mod host;
#[cfg(windows)]
mod text_store;
#[cfg(windows)]
mod uielement_sink;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut pick = false;
    let mut auto = false;
    let mut text = None;
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--auto-pick" => {
                pick = true;
                auto = true;
            }
            "--auto" => auto = true,
            "--text" => {
                text = iter.next().cloned();
                auto = true;
            }
            _ => {}
        }
    }
    host::run(auto, pick, text);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("cloudime-uiless-host 只在 Windows 上运行");
}
