//! Standalone fake Leanote server: the counterpart for the Swift contract tests and manual QA
//! (`.scratch/ios-swift/issues/02-login-sync-store.md`).
//!
//! Usage: `cargo run -p leanote-fakeserver --bin fake-server -- [--host ADDR] [--port N]`
//! Seeds a small demo dataset so a client sees notebooks, notes, tags and contents after login.

use serde_json::{json, Map, Value};

use leanote_fakeserver::{start_on, EMAIL, PWD};

fn notebook(id: &str, title: &str, seq: i64, parent: &str, usn: i64) -> Value {
    json!({
        "NotebookId": id, "Title": title, "Seq": seq, "ParentNotebookId": parent,
        "Usn": usn, "IsDeleted": false, "IsDirty": false,
        "CreatedTime": "2026-01-01T00:00:00Z", "UpdatedTime": "2026-01-01T00:00:00Z",
    })
}

fn note(id: &str, notebook_id: &str, title: &str, tags: &[&str], usn: i64, updated: &str) -> Value {
    json!({
        "NoteId": id, "NotebookId": notebook_id, "Title": title,
        "IsTrash": false, "IsMarkdown": true, "Tags": tags, "Files": [],
        "IsDeleted": false, "IsDirty": false,
        "CreatedTime": "2026-01-01T00:00:00Z", "UpdatedTime": updated,
        "Usn": usn,
    })
}

fn seed(srv: &leanote_fakeserver::FakeServer) {
    srv.set_sync_usn(9);
    srv.set_notebooks(vec![
        notebook("nb1", "AI札", 1, "", 1),
        notebook("nb2", "Work", 2, "", 2),
        notebook("nb3", "Work / iOS", 3, "nb2", 3),
    ]);
    srv.set_notes(vec![
        note("n1", "nb1", "FTS5 bigram", &["ios", "search"], 4, "2026-02-03T00:00:00Z"),
        note("n2", "nb3", "Swift shell", &["ios", "swift"], 5, "2026-02-02T00:00:00Z"),
        note("n3", "nb2", "Sync plan", &["sync"], 6, "2026-02-01T00:00:00Z"),
        note("n4", "nb3", "Scroll ripple", &["ios"], 7, "2026-01-20T00:00:00Z"),
        note("n5", "nb1", "Math", &[], 8, "2026-01-10T00:00:00Z"),
    ]);
    srv.set_tags(vec![
        json!({"TagId": "t1", "Tag": "ios", "Usn": 9, "IsDeleted": false}),
        json!({"TagId": "t2", "Tag": "swift", "Usn": 9, "IsDeleted": false}),
        json!({"TagId": "t3", "Tag": "search", "Usn": 9, "IsDeleted": false}),
        json!({"TagId": "t4", "Tag": "sync", "Usn": 9, "IsDeleted": false}),
    ]);
    let mut contents = Map::new();
    contents.insert("n1".into(), json!("# FTS5 bigram\n\n中文两字一组。"));
    contents.insert(
        "n2".into(),
        json!("# Swift shell\n\n- [ ] 真机验证\n- [x] 外壳\n\n| 项 | 值 |\n| --- | --- |\n| 最低 iOS | 26.0 |\n| 依赖 | GRDB、Textual、Demark |\n\n```swift\nstruct Leanote: App {\n    var body: some Scene { WindowGroup { RootView() } }\n}\n```"),
    );
    contents.insert("n3".into(), json!("# Sync plan\n\n6 路并发。"));
    contents.insert(
        "n4".into(),
        json!("# Scroll ripple\n\n$$E = mc^2$$\n\n$$\na^2 + b^2 = c^2\n$$\n\n整段 $x_i$\n\n行内 $a^2$ 与 $\\frac{p}{q}$。\n\n```mermaid\ngraph TD; A-->B\n```"),
    );
    contents.insert("n5".into(), json!("# Math\n\n$$\n\\int_0^1 x^2 dx\n$$\n\n行内 $x^2$ 公式。"));
    srv.set_contents(contents);
}

#[tokio::main]
async fn main() {
    let mut port = 18080u16;
    let mut host = "127.0.0.1".to_string();
    let mut note_override: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                port = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| panic!("--port needs a number"));
            }
            "--host" => {
                host = args.next().unwrap_or_else(|| panic!("--host needs an address"));
            }
            // 调试用：用指定文件的 markdown 覆盖 n2「Swift shell」的正文，复现某篇笔记的渲染问题。
            "--note-file" => {
                let path = args.next().unwrap_or_else(|| "--note-file needs a path".to_string());
                note_override = Some(std::fs::read_to_string(path).expect("read --note-file"));
            }
            other => panic!("unknown argument: {other}"),
        }
    }
    let srv = start_on(&format!("{host}:{port}")).await;
    seed(&srv);
    if let Some(content) = note_override {
        let mut contents = srv.contents();
        contents.insert("n2".into(), json!(content));
        srv.set_contents(contents);
    }
    println!("fake leanote server at {}", srv.url());
    println!("login: {EMAIL} / {PWD}");
    std::future::pending::<()>().await;
}
