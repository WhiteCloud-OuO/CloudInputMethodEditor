//! 联网下载青简释义表，确认云朵的 `Glossary` 能直接打开。
//!
//! 默认跳过：`cargo test -p cloudime-translate --test download -- --ignored`。

use std::sync::atomic::AtomicBool;

use cloudime_glossary_store as store;
use cloudime_translate::Glossary;

#[test]
#[ignore = "联网下载青简德语 / 西语 / 日语 / 越南语释义表"]
fn a_downloaded_glossary_opens_and_looks_up_words() {
    let dir = std::env::temp_dir().join(format!(
        "cloudime-downloaded-glossary-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let index = store::builtin_index();
    for id in ["glossary-de", "glossary-es", "glossary-ja", "glossary-vi"] {
        let entry = index.entry(id).expect("下载索引里的词典").clone();
        let installed = store::install(&entry, &dir, &AtomicBool::new(false)).expect("下载并安装");
        let glossary = Glossary::open(&installed.path).expect("打开下载的 .qj");
        assert!(glossary.len() > 1000, "{id} 词条数只有 {}", glossary.len());
        assert!(glossary.lookup("你好").is_some(), "{id} 里查不到「你好」");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
