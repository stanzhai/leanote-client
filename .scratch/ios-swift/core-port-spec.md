# Port spec: leanote-core → Swift (read-only clone)

Paths are relative to `crates/`. Not read: `vendor/`, other crates, `leanote-core/src/embed.rs` (only grepped), `leanote-http/src/mcp.rs`.

**Not found:** `leanote-http` contains no leanote server client. It is a loopback axum server (`127.0.0.1:8912`, `crates/leanote-http/src/lib.rs:28-29`) for `/api/ping`, `/api/note/addNote`, `/api/note/updateNote`, `/mcp`, `/sse`, `/messages`. All server HTTP lives in `crates/leanote-core/src/sync.rs` (ureq). Also not found: any serde response struct for the sync endpoints (responses are parsed as untyped `serde_json::Value`), `LastSyncTime` anywhere in leanote-core, any `CREATE TRIGGER`, any FTS5 tokenizer option, and any NOTLOGIN-specific code path.

---

## 1. SQLite schema

### File location
- File name: `pub const DB_FILE: &str = "leanote.db";` (`leanote-core/src/lib.rs:179`).
- `app_data_dir()` (`lib.rs:197-226`): if env `LEANOTE_DATA_DIR` (const `DATA_DIR_ENV`, `lib.rs:194`) is set and non-empty → `<that>/leanote`. Otherwise on macOS/iOS: `$HOME/Library/Application Support/leanote` (when `XDG_CONFIG_HOME` is unset).
- `Store::open(dir, user_id)` (`lib.rs:243-270`): `create_dir_all(dir)`, then `Connection::open(dir.join(DB_FILE))`.
- Mobile (`leanote-mobile/src/app.rs:40,52,357-362`, `login.rs:123-125`): always `Store::open(app_data_dir(), uid)`. Android sets `LEANOTE_DATA_DIR = app.internal_data_path()` (`leanote-mobile/src/lib.rs:66-67`). The iOS entry (`lib.rs:136-153`) sets no env, so on iOS the path is `$HOME/Library/Application Support/leanote/leanote.db` [INFERENCE: `HOME` inside the iOS sandbox is the app container].
- Pragmas at open (`lib.rs:251-253`): `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`.

### SCHEMA (`lib.rs:1603-1704`, verbatim, run via `execute_batch` on every open)
```sql
CREATE TABLE IF NOT EXISTS notebooks (
    NotebookId TEXT PRIMARY KEY,
    UserId TEXT NOT NULL,
    Title TEXT NOT NULL,
    ParentNotebookId TEXT NOT NULL DEFAULT '',
    Seq INTEGER NOT NULL DEFAULT 0,
    Usn INTEGER NOT NULL DEFAULT 0,
    LocalIsNew INTEGER NOT NULL DEFAULT 0,
    IsDirty INTEGER NOT NULL DEFAULT 0,
    LocalIsDelete INTEGER NOT NULL DEFAULT 0,
    CreatedTime INTEGER NOT NULL DEFAULT 0,
    UpdatedTime INTEGER NOT NULL DEFAULT 0,
    ServerNotebookId TEXT DEFAULT NULL
);
CREATE TABLE IF NOT EXISTS notes (
    NoteId TEXT PRIMARY KEY,
    UserId TEXT NOT NULL,
    NotebookId TEXT NOT NULL,
    Title TEXT NOT NULL DEFAULT '',
    Content TEXT NOT NULL DEFAULT '',
    "Desc" TEXT NOT NULL DEFAULT '',
    ImgSrc TEXT NOT NULL DEFAULT '',
    Tags TEXT NOT NULL DEFAULT '',
    Abstract TEXT NOT NULL DEFAULT '',
    IsMarkdown INTEGER NOT NULL DEFAULT 1,
    IsTrash INTEGER NOT NULL DEFAULT 0,
    IsDeleted INTEGER NOT NULL DEFAULT 0,
    IsDirty INTEGER NOT NULL DEFAULT 0,
    LocalIsNew INTEGER NOT NULL DEFAULT 0,
    LocalIsDelete INTEGER NOT NULL DEFAULT 0,
    IsBlog INTEGER NOT NULL DEFAULT 0,
    Star INTEGER NOT NULL DEFAULT 0,
    Usn INTEGER NOT NULL DEFAULT 0,
    CreatedTime INTEGER NOT NULL DEFAULT 0,
    UpdatedTime INTEGER NOT NULL DEFAULT 0,
    ServerNoteId TEXT DEFAULT NULL
);
CREATE TABLE IF NOT EXISTS tags (
    TagId TEXT PRIMARY KEY,
    UserId TEXT NOT NULL,
    Tag TEXT NOT NULL,
    IsDirty INTEGER NOT NULL DEFAULT 0,
    Count INTEGER NOT NULL DEFAULT 0,
    LocalIsDelete INTEGER NOT NULL DEFAULT 0,
    Usn INTEGER NOT NULL DEFAULT 0,
    CreatedTime INTEGER NOT NULL DEFAULT 0,
    UpdatedTime INTEGER NOT NULL DEFAULT 0,
    UNIQUE(UserId, Tag)
);
CREATE TABLE IF NOT EXISTS accounts (
    UserId TEXT PRIMARY KEY,
    Email TEXT NOT NULL DEFAULT '',
    Username TEXT NOT NULL DEFAULT '',
    Host TEXT NOT NULL DEFAULT '',
    Token TEXT NOT NULL DEFAULT '',
    LastSyncUsn INTEGER NOT NULL DEFAULT -1,
    IsActive INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS sync_conflicts (
    ServerNoteId TEXT PRIMARY KEY,
    LocalNoteId TEXT NOT NULL,
    ServerNote TEXT NOT NULL,
    LocalTitle TEXT NOT NULL,
    LocalContent TEXT NOT NULL,
    ServerContent TEXT NOT NULL,
    CreatedTime INTEGER NOT NULL DEFAULT 0,
    Resolved INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS note_history (
    HistoryId TEXT PRIMARY KEY,
    NoteId TEXT NOT NULL,
    UserId TEXT NOT NULL,
    Title TEXT NOT NULL DEFAULT '',
    Content TEXT NOT NULL,
    CreatedTime INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS images (
    LocalId TEXT PRIMARY KEY,
    UserId TEXT NOT NULL,
    ServerId TEXT NOT NULL DEFAULT '',
    FileName TEXT NOT NULL DEFAULT '',
    Mime TEXT NOT NULL DEFAULT '',
    Bytes BLOB NOT NULL,
    Size INTEGER NOT NULL DEFAULT 0,
    CreatedTime INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS embeddings (
    note_id TEXT PRIMARY KEY,
    content_hash TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS search_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_images_server ON images(ServerId);
CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(UpdatedTime DESC);
CREATE INDEX IF NOT EXISTS idx_notes_notebook ON notes(NotebookId);
CREATE INDEX IF NOT EXISTS idx_notebooks_user_title ON notebooks(UserId, Title);
CREATE INDEX IF NOT EXISTS idx_note_history_note ON note_history(NoteId, CreatedTime DESC);
```
(The source writes `\"Desc\"` inside a Rust string; the SQL text is `"Desc"`.) No foreign keys are declared anywhere. Triggers: not found.

### Virtual tables
- `notes_fts` is created in migration v3 (`lib.rs:317-318`), not in SCHEMA:
  `CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(note_id UNINDEXED, title, body, tags)` — default `unicode61` tokenizer, no options.
- `vec_notes ... USING vec0(` (`embed.rs:231`) — created by `Store::embed_stale`, outside the scoped files; not read.

### user_version migrations (`lib.rs:288-338`)
Fresh DB: `user_version` is 0, each step runs, final value **3**.
- v<1: `SELECT NoteId, Tags FROM notes WHERE Tags LIKE '[%'`; rows parsed as `Vec<String>` are rewritten as CSV via `UPDATE notes SET Tags=?2 WHERE NoteId=?1`. Set 1.
- v<2: no-op, set 2.
- v<3: create `notes_fts` (above), then for every row of `SELECT NoteId, Title, Content, Tags, IsMarkdown<>0 FROM notes` call `search::update_fts`. Set 3.
- Other pragmas: only those above. `PRAGMA journal_mode` is read at `lib.rs:1354`.

---

## 2. Pull sync algorithm (`leanote-core/src/sync.rs`)

### Constants and helpers
- `pub const MAX_ENTRY: i64 = 200;` (`sync.rs:14`).
- JSON accessors (`sync.rs:682-694`): `str_field` (`as_str` else `""`), `i64_field` (`as_i64` else 0), `bool_field` (`as_bool` else false). All are type-strict: `"IsTrash":"1"` parses as false.
- `urlencode` (`sync.rs:658-671`): unreserved `A-Z a-z 0-9 - _ . ~`, everything else `%XX` uppercase.
- `client_version()` (`sync.rs:608`): `"{OS}_{ARCH}"`. `mac_addr()` (`sync.rs:614`): first getifaddrs link address, lowercase colon hex, fallback `00:00:00:00:00:00`.
- Agent (`sync.rs:598-606`): connect timeout 10 s, global 60 s, 4xx/5xx not treated as transport errors.
- `go_now_ms(v, now)` (`sync.rs:698-735`): parses `"YYYY-MM-DDTHH:MM:SS…"` as **UTC** ignoring fractional seconds (field at [10] must be `T`; h/m/s at 11-13/14-16/17-19; month outside 1..=12 or non-string → `now`). `now_ms()` (`sync.rs:1621`) is epoch milliseconds.
- `plain_desc(content)` (`lib.rs:1485`): replace `\n`→` `, remove all `#`, take first 50 **chars**, trim. `Abstract` = first 500 chars of content.

### full_sync (`sync.rs:843-909`)
1. For kinds in order `"notebook"`, `"note"`, `"tag"`: `usn = -1`; loop `sync_chunk(kind, usn)`; break if empty; apply the chunk in one transaction; add `rows.len()` to stats; break if `rows.len() < 200`; else `usn = i64_field(last row, "Usn")`.
2. Content phase: `store.notes_needing_content()` → for each `(sid, title)`: `get_note_content(sid)` → `set_note_content_by_server_id(sid, content)`, `contents += 1`. On failure: `Api(msg)` → message `"{msg}; note 「{title}」"`, other → `to_string()`; pushed to `stats.content_failures`; the sync continues.
3. `let _ = pull_missing_images(api, store);` (errors ignored).
4. `server_usn = api.get_sync_state()?` then `set_last_sync_usn(server_usn)`. This is the only place the cursor is written.

### incr_sync (`sync.rs:1082-1201`), pull paths only
Up to 5 rounds; `again` starts false.
- `last = last_sync_usn()`; `server_usn = get_sync_state()?`.
- If `server_usn > last`:
  1. Kinds `"notebook"` then `"tag"`: `usn = last`, same loop as full sync (`apply_sync_notebooks` / `apply_sync_tags`).
  2. `"note"`: `usn = last`, loop `apply_incr_notes(store, rows, api, now)`; accumulate `updated` pairs.
  3. Content phase over `content_targets` = `notes_needing_content()` plus `updated` pairs not already present; `fetch_content(store, sid, title, None, …)` per pair.
  4. `set_last_sync_usn(get_sync_state()?)`.
- If `server_usn == last && !again` (stale-body repair): walk `note/getSyncNotes` from `usn = -1` in 200-chunks; per chunk `store.stale_bodies(rows)` → `fetch_content(..., Some(ut))`, and `repair_blog_flags(store, rows, now)`.
- Push phase omitted here (outside pull scope).
- `check_need_incr_sync_again` (`sync.rs:911-923`): `last+1 == usn` → `set_last_sync_usn(usn)`; `last > usn` → nothing; else `need_again = true`.
- Mobile calls `incr_sync` from `start_incr_sync` (`leanote-mobile/src/app.rs:225-238`) and `full_sync` from `start_full_sync` (`app.rs:347-364`).

### USN / LastSyncUsn storage
- `accounts.LastSyncUsn INTEGER NOT NULL DEFAULT -1`; written with `UPDATE accounts SET LastSyncUsn=?1 WHERE IsActive=1` (`sync.rs:1864`), read with `SELECT LastSyncUsn FROM accounts WHERE IsActive=1` → `-1` when no row (`sync.rs:1871-1882`).
- `LastSyncTime`: not found.
- Login upsert (`sync.rs:1632-1656`):
```sql
UPDATE accounts SET IsActive=0 WHERE UserId<>?1;
INSERT INTO accounts (UserId, Email, Username, Host, Token, IsActive, LastSyncUsn)
VALUES (?1,?2,?3,?4,?5,1,-1)
ON CONFLICT(UserId) DO UPDATE SET
    Email=excluded.Email, Username=excluded.Username, Host=excluded.Host,
    Token=excluded.Token, IsActive=1
```
  Note: the conflict branch does not touch `LastSyncUsn`.
- `active_account`: `SELECT UserId, Email, Username, Host, Token FROM accounts WHERE IsActive=1` (`sync.rs:1884`).

### Chunk request (`sync_chunk`, `sync.rs:234-257`)
GET `{host}/api/{path}?token=..&afterUsn={usn}&maxEntry=200`. Paths: `notebook/getSyncNotebooks`, `note/getSyncNotes`, `tag/getSyncTags`. Body must be a JSON array, else `Api("expected array from {path}, got {other}")`.

### Upserts

**Notebooks** (`apply_sync_notebooks`, `sync.rs:1666-1700`, one transaction per chunk):
- `IsDeleted` true → `DELETE FROM notebooks WHERE ServerNotebookId=?1`.
- Else:
```sql
INSERT INTO notebooks (NotebookId, UserId, Title, ParentNotebookId, Seq, Usn,
    LocalIsNew, IsDirty, LocalIsDelete, ServerNotebookId, CreatedTime, UpdatedTime)
 VALUES (?1,?2,?3,?4,?5,?6,0,0,0,?1,?7,?8)
 ON CONFLICT(NotebookId) DO UPDATE SET
    Title=excluded.Title, ParentNotebookId=excluded.ParentNotebookId,
    Seq=excluded.Seq, Usn=excluded.Usn, IsDirty=0, LocalIsNew=0,
    LocalIsDelete=0, ServerNotebookId=excluded.ServerNotebookId,
    UpdatedTime=excluded.UpdatedTime
```
- Mapping: NotebookId←`NotebookId` (also = ServerNotebookId, ?1), UserId←store user_id, Title←`Title`, ParentNotebookId←`ParentNotebookId`, Seq←`Seq`, Usn←`Usn`, CreatedTime←`go_now_ms(CreatedTime, now)`, UpdatedTime←`go_now_ms(UpdatedTime, now)`. Conflict target is `NotebookId` (not updated on conflict).

**Notes, full** (`apply_sync_notes`, `sync.rs:1711-1772`, one transaction per chunk):
- `IsDeleted` true → `DELETE FROM notes_fts WHERE note_id=?1` then `DELETE FROM notes WHERE ServerNoteId=?1`. Hard delete; `IsTrash` rows are upserted with `IsTrash=1`, not deleted.
- Tags: array of strings → `join(",")`; string → parse as JSON `Vec<String>` and join, else the raw string; anything else → `""`.
```sql
INSERT INTO notes (NoteId, UserId, NotebookId, Title, Content, "Desc", ImgSrc,
    Tags, Abstract, IsMarkdown, IsTrash, IsDeleted, IsDirty, LocalIsNew,
    LocalIsDelete, IsBlog, Star, Usn, CreatedTime, UpdatedTime, ServerNoteId)
 VALUES (?1,?2,?3,?4,'','','',?5,'',?6,?7,0,0,0,?11,0,0,?8,?9,?10,?1)
 ON CONFLICT(NoteId) DO UPDATE SET
    NotebookId=excluded.NotebookId, Title=excluded.Title, Tags=excluded.Tags,
    IsMarkdown=excluded.IsMarkdown, IsTrash=excluded.IsTrash,
    IsBlog=excluded.IsBlog,
    Usn=excluded.Usn, IsDirty=0, LocalIsNew=0, LocalIsDelete=0,
    ServerNoteId=excluded.ServerNoteId, Content='',
    UpdatedTime=excluded.UpdatedTime
```
- Params: ?1 NoteId←`NoteId` (=ServerNoteId), ?2 store user_id, ?3 NotebookId←`NotebookId`, ?4 Title←`Title`, ?5 tags CSV, ?6 `IsMarkdown`, ?7 `IsTrash`, ?8 `Usn`, ?9 `go_now_ms(CreatedTime)`, ?10 `go_now_ms(UpdatedTime)`, ?11 `IsBlog`.
- Fixed on insert: `Content`, `Desc`, `ImgSrc`, `Abstract` = `''`, `IsDeleted=0`, `IsDirty=0`, `LocalIsNew=0`, `LocalIsDelete=0`, `Star=0`.
- On update `Content` is reset to `''` and `Desc`/`Abstract` are left untouched; `CreatedTime`, `Star`, `IsDeleted` stay local. `Abstract` is never filled from the server's `Abstract`.
- After each row: `update_fts(&tx, server_id, Title, "", tags, IsMarkdown)` (title and tags indexed, empty body).

**Notes, incremental** (`apply_incr_notes`, `sync.rs:1530-1595`, per row, no transaction):
- `IsDeleted` true: if a local row with `ServerNoteId` exists and `IsDirty` → `UPDATE notes SET IsDirty=0, LocalIsDelete=0 WHERE NoteId=?1` (`note_set_not_dirty_not_delete`, `sync.rs:2099`); else `DELETE FROM notes WHERE ServerNoteId=?1` (`sync.rs:2189`; no FTS delete here — `reconcile_fts` removes the orphan at next search).
- No local row → `apply_sync_notes([row], now)`.
- `Usn` equal to local and not dirty and `IsBlog` differs → `apply_note_metadata`. Otherwise equal-Usn rows are skipped.
- Usn differs, local dirty: `get_note_content`; content differs → `record_conflict`; equal → `apply_note_metadata`; fetch error → `record_conflict(..., server_content="")`.
- Usn differs, local clean → `apply_note_metadata(row, now)`, push `(NoteId, Title)` into `updated`.

**apply_note_metadata** (`sync.rs:2206-2247`):
```sql
UPDATE notes SET NotebookId=?2, Title=?3, Tags=?4, IsMarkdown=?5, IsTrash=?6,
    Usn=?7, IsDirty=0, LocalIsNew=0, LocalIsDelete=0, ServerNoteId=?8,
    UpdatedTime=?9, IsBlog=?10
 WHERE ServerNoteId=?1
```
Params in order: `NoteId`, `NotebookId`, `Title`, tags (array→join; string used raw, not JSON-parsed), `IsMarkdown`, `IsTrash`, `Usn`, `NoteId`, `go_now_ms(UpdatedTime, now)`, `IsBlog`. Content, Desc, Abstract, CreatedTime untouched.

**Tags** (`apply_sync_tags`, `sync.rs:1777-1803`):
```sql
INSERT INTO tags (TagId, UserId, Tag, IsDirty, Count, LocalIsDelete, Usn,
    CreatedTime, UpdatedTime)
 VALUES (?1,?2,?3,0,1,?4,?5,?5,?5)
 ON CONFLICT(UserId, Tag) DO UPDATE SET
    Usn=excluded.Usn, IsDirty=0, UpdatedTime=excluded.UpdatedTime
```
Params: fresh `Id::new()` (24 hex chars, `lib.rs:24-29`), user_id, `Tag`, `Usn`, `now` (note: the ?4 slot receives `usn`, ?5 receives `now`). Then if `IsDeleted`: `UPDATE tags SET LocalIsDelete=1 WHERE UserId=?1 AND Tag=?2`. `Count` is always 1 and never updated by sync.

### Content fetch
- `get_note_content(server_note_id)` (`sync.rs:260-279`): GET `note/getNoteContent?token=..&noteId={id}`; reads string `Content` (else `""`); result passed through `normalize_server_content`.
- `normalize_server_content` (`sync.rs:1000-1032`): for each occurrence of `/api/file/getImage?fileId=`, look backwards for the nearest `http://` or `https://`; if the text between is a non-empty host with no `/ " ' ( )` or whitespace, drop the scheme+host; otherwise copy untouched.
- `set_note_content_by_server_id` (`sync.rs:1838-1853`): `UPDATE notes SET Content=?2, "Desc"=?3, Abstract=?4 WHERE ServerNoteId=?1` with `plain_desc(content)` and first 500 chars; then `update_fts_body`.
- `set_note_content_ut_by_server_id` (`sync.rs:1858-1879`): same plus `, UpdatedTime={v}` when `updated_time` is Some.
- `notes_needing_content` (`sync.rs:1822`): `SELECT ServerNoteId, Title FROM notes WHERE ServerNoteId IS NOT NULL AND Content='' AND LocalIsDelete=0`.
- `stale_bodies` (`sync.rs:1801-1817`): row skipped if `NoteId` empty or `IsDeleted`; needs a local row with `!is_dirty && n.updated_time < go_now_ms(UpdatedTime, 0)`; returns `(sid, local title, server UpdatedTime ms)`.
- `pull_missing_images` (`sync.rs:1044-1080`): for every `list_notes()` note, each id from `image_ids_in_content` (`lib.rs:1004-1021`: ids after `leanote://file/getImage?fileId=` or `/api/file/getImage?fileId=`, chars `[A-Za-z0-9_]`); if no row or empty `Bytes`, `get_image(id)`; insert with `LocalId = ServerId = id`, `FileName = "{id}.png"`, `CreatedTime = 0`. Failures skipped.

### SyncStats (`sync.rs:816-826`)
`notebooks`, `notes`, `contents`, `tags: usize` — row counts per kind across chunks (`contents` counts successful writes) — and `content_failures: Vec<String>`.

### SyncError (`sync.rs:32-35`)
```rust
#[derive(Debug)]
pub enum SyncError {
    Unconnected(String),
    Api(String),
}
```
Display: `unconnected: {e}` / `{msg}`.

| Variant | Condition | Ref |
|---|---|---|
| `Api(Msg)` | `auth/login` with `Ok != true`; `Msg` string or `"LoginFailed"` | sync.rs:67-73 |
| `Api("expected array from {path}, got {other}")` | chunk endpoint returned a non-array | sync.rs:251-255 |
| `Api("{method} api/{path}[; params: k=v&…]: {Msg or \"\"}")` | any response that is a JSON object with `Ok == false` | sync.rs:198-214 |
| `Api("notExists")` | `file/getImage` with `content-type` starting `application/json` | sync.rs:349-351 |
| `Api("{method} api/{path}: HTTP {status}[; params: …][; form: …][; body: ≤500 chars]")` | non-2xx status | sync.rs:151-183 |
| `Unconnected(e)` | transport error, JSON decode error, SQLite error (`db_err`), body read error on get_image | sync.rs:121-133, 352, 984 |

NOTLOGIN: no dedicated detection. A `{"Ok":false,"Msg":"NOTLOGIN"}` body yields `Api("GET api/user/getSyncState; params: macAddr=…&v=…: NOTLOGIN")`, which propagates with `?` out of both syncs (before any chunk is fetched). Content-fetch failures never abort a sync; every other `Api` error does.

---

## 3. HTTP types (all in `sync.rs`)

URL builder (`sync.rs:111-121`): `"{host}/api/{path}?token={urlencode(token)}"` then `&{k}={urlencode(v)}` per param. `host` has no trailing-slash normalisation. POST uses `send_form` (ureq: `application/x-www-form-urlencoded`).

| Endpoint | Method | Query | Form | Response read | Ref |
|---|---|---|---|---|---|
| `auth/login` | POST | `token=` (empty), `macAddr`, `v` | `email`, `pwd` | `Ok` (bool), `Msg` (string), `UserId`, `Email`, `Username`, `Token` (strings) | sync.rs:61-90 |
| `auth/logout` | POST | `macAddr`, `v` | none | ignored | sync.rs:97-104 |
| `user/getSyncState` | GET | `macAddr`, `v` | — | `LastSyncUsn` (`as_i64`, else 0) | sync.rs:217-229 |
| `notebook/getSyncNotebooks` | GET | `afterUsn`, `maxEntry=200` | — | array of objects: `NotebookId`, `Title`, `ParentNotebookId`, `Seq`, `Usn`, `IsDeleted` (bool), `CreatedTime`, `UpdatedTime` (time strings) | sync.rs:234-257, 1666-1700 |
| `note/getSyncNotes` | GET | `afterUsn`, `maxEntry=200` | — | array of objects: `NoteId`, `NotebookId`, `Title`, `Tags` (array of strings, or JSON string), `IsMarkdown`, `IsTrash`, `IsBlog`, `IsDeleted` (bool), `Usn`, `CreatedTime`, `UpdatedTime` | sync.rs:1711-1772, 2206 |
| `tag/getSyncTags` | GET | `afterUsn`, `maxEntry=200` | — | array of objects: `Tag`, `Usn`, `IsDeleted` | sync.rs:1777 |
| `note/getNoteContent` | GET | `noteId` | — | `Ok`/`Msg` envelope; `Content` (string) | sync.rs:260-279 |
| `file/getImage` | GET | `fileId` | — | raw bytes; `content-type` header (default `image/png`) | sync.rs:330-355 |

- Envelope rule `ok_or_api` (`sync.rs:198-214`): failure only when the body is an object with `Ok == false`; arrays and objects lacking `Ok` pass.
- `Account` (`lib.rs:165-173`): `user_id, email, username, host, token: String, is_active: bool`.
- Time strings: `"YYYY-MM-DDTHH:MM:SS…"` parsed as UTC by `go_now_ms`; push format `"{YYYY-MM-DD} hh:mm:ss"` UTC (`fmt_datetime`, `sync.rs:789`, push-only).

---

## 4. Search (`leanote-core/src/search.rs`)

Constants: `KNN_K = 100` (line 20), `RRF_K: f32 = 60.0` (25), `fts_fetch(limit) = clamp(limit, 100, 1000)` (21-23).

### Index tokenizer (`bigram_tokenize`, `search.rs:32-58`, verbatim)
```rust
pub fn bigram_tokenize(text: &str) -> Vec<String> {
    fn flush(run: &mut Vec<char>, out: &mut Vec<String>) {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            out.push(run[0].to_string());
        } else {
            for c in run.iter() {
                out.push(c.to_string());
            }
            for w in run.windows(2) {
                out.push(w.iter().collect());
            }
        }
        run.clear();
    }
    let mut out = Vec::new();
    let mut run: Vec<char> = Vec::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            run.extend(c.to_lowercase());
        } else {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    out
}
```
`c.is_alphanumeric()` and `c.to_lowercase()` are Unicode-aware (`to_lowercase` can yield several chars, e.g. `İ`). Expected: `"笔记搜索"` → `笔 记 搜 索 笔记 记搜 搜索`; `"Hello, Rust"` → `h e l l o he el ll lo r u s t ru us st`.

### Query tokenizer (`query_phrases`; 2026-12-25 起)
Same run logic, but one token list per run; per run emit bigrams only (`run.windows(2)`); a 1-char run emits the unigram. `"Meeting"` → one list `me ee et ti in ng`; `"this week"` → two lists. Runs must stay separate: the index puts the next run's unigrams between runs, so a single phrase spanning a word boundary never matches (that was the "this week finds nothing" bug).

### MATCH expressions (`fts_expr` / `title_expr`)
```rust
pub(crate) fn fts_expr(query: &str) -> Option<String> { match_expr(query, "") }
pub(crate) fn title_expr(query: &str) -> Option<String> { match_expr(query, "title:") }

fn match_expr(query: &str, column: &str) -> Option<String> {
    let phrases = query_phrases(query);
    (!phrases.is_empty()).then(|| {
        phrases.iter().map(|toks| format!("{column}\"{}\"", toks.join(" "))).collect::<Vec<_>>().join(" ")
    })
}
```
One double-quoted phrase per run, phrases AND-ed (implicit AND): a multi-word query hits every note containing all the words, in any column, not necessarily adjacent. `title_expr` prefixes every phrase with the `title:` column filter — true when the title alone satisfies the query. No escaping (tokens never contain `"`), no operators, no prefix `*`. Examples: `"笔记搜索"` → `"笔记 记搜 搜索"`; `"this week"` → `"th hi is" "we ee ek"`; `"  ,, "` → `None`.

### Index writes (`update_fts` 147-171, `update_fts_body` 177-194, `plain_text` 106-112, `strip_html` 119-138)
```sql
DELETE FROM notes_fts WHERE note_id=?1;
INSERT INTO notes_fts (note_id, title, body, tags) VALUES (?1,?2,?3,?4);
UPDATE notes_fts SET body=?2 WHERE note_id=?1;
SELECT IsMarkdown<>0 FROM notes WHERE NoteId=?1;
```
Column values are `bigram_tokenize(..).join(" ")` of: title; `plain_text(content, is_markdown)` (markdown: raw; HTML: `strip_html`); tags CSV. `strip_html`: `<` starts a tag, `>` ends it and emits a space; then replaces `&nbsp;`→` `, `&amp;`→`&`, `&lt;`→`<`, `&gt;`→`>`, `&quot;`→`"`, `&#39;`→`'`. Body-only refresh looks the note up by `note_id = ServerNoteId` and defaults `is_md = true` if the row is missing.

### Candidate SQL (`fts_candidates`)
```sql
SELECT f.note_id FROM notes_fts f
        JOIN notes n ON n.NoteId = f.note_id
        WHERE notes_fts MATCH ?1
          AND n.IsTrash=0 AND n.LocalIsDelete=0 AND n.IsDeleted=0
        ORDER BY {order} LIMIT ?2
```
`order` = `bm25(notes_fts), f.rowid` for the all-column list (?1 = `fts_expr`, ?2 = `fts_fetch(limit)`) and `length(n.Title), f.rowid` for the title-only list (?1 = `title_expr`, ?2 = -1 = uncapped). Any prepare error returns empty. Title hits are ordered by title length, not by bm25: FTS5's bm25 normalizes by whole-row size, so a long body would bury an exact-title match.

### reconcile_fts (267-303)
Runs before every search: `SELECT note_id FROM notes_fts` and `SELECT NoteId, Title, Content, Tags, IsMarkdown<>0 FROM notes`; deletes FTS rows with no note; inserts missing ones via `update_fts`. Existing rows are not refreshed.

### search_hybrid (306-337)
Returns empty for blank query or `limit == 0`. Vector path only when an embedding config is present and `store.vec_loaded`. Then `rrf_fuse(&fts, &vec)`, stable-sorted by title-hit rank (title hits lead, shortest title first; everything else keeps the fused order), `.take(limit)`; each id loaded with `store.get_note` (live filter); `score = hit_score(note, query.lowercased())`, `excerpt = excerpt(note, query)`. iOS has no vector path: `Search.search` fuses nothing, it applies the same title-first ordering to the bm25 list.

```rust
pub struct SearchHit {
    pub note: Note,
    pub score: u32,
    pub excerpt: String,
    pub matched_via: Vec<&'static str>,  // "fts" and/or "vec"
}
```
(`lib.rs:1388-1396`)

**hit_score** (`lib.rs:1429-1437`): `title.contains(kw)*3 + tags.any(contains)*2 + content.contains(kw)*1`, all on `to_lowercase()` strings. For FTS hits this is often 0.

**excerpt** (`lib.rs:1442-1474`), in UTF-16 code units, on lowercased content:
- `i = content.lower().find(kw_lower)`; `start = max(0, i-30)`; `end = min(len, i + keyword.utf16.count + 50)`.
- Prefix `"..."` if `start > 0`; suffix `"..."` if `end < len`; `\n` replaced by space in the slice.
- No hit in Content: first 80 UTF-16 units of `Desc`, or of Content when `Desc` is empty and Content is not. No ellipses in that case.

`Note` (`lib.rs:80-100`): `note_id, user_id, notebook_id, title, content, desc, img_src, tags: Vec<String>, abstract_, is_markdown, is_trash, is_dirty, is_new, is_deleted, is_blog, star, created_time: i64, updated_time: i64`.

---

## 5. Queries the mobile app uses

`NoteMeta` (`lib.rs:145-163`): `note_id, notebook_id, title, desc, tags: Vec<String>, is_markdown, is_trash, star, is_blog, updated_time`. Tags parse: `""` → `[]`, else `split(',')` (`lib.rs:1500-1506`).

```rust
pub(crate) const NOTES_META_LIVE: &str = "SELECT NoteId, NotebookId, Title, \"Desc\", Tags,
    IsMarkdown, IsTrash, Star, IsBlog, UpdatedTime
 FROM notes WHERE IsTrash=0 AND LocalIsDelete=0 AND IsDeleted=0";
```
(`lib.rs:184-188`)

| Call (`leanote-mobile/src/notes_tab.rs`) | SQL | Ref |
|---|---|---|
| `recent()` :165 → `list_notes_meta_recent(20)` (`RECENT_LIMIT: usize = 20`, :13) | `{NOTES_META_LIVE} ORDER BY UpdatedTime DESC, rowid ASC LIMIT 20` (limit is `max(1)`) | lib.rs:439-447 |
| `notebooks()` :172 → `Store::notebooks()` | `SELECT NotebookId, UserId, Title, ParentNotebookId, Seq, LocalIsNew, IsDirty, LocalIsDelete FROM notebooks WHERE LocalIsDelete=0 ORDER BY Seq, rowid` | lib.rs:631-654 |
| `tags()` :195 → `tag_note_counts()` | below | lib.rs:475-487 |
| `notes_for(Notebook)` :202 → `list_notes_filtered_meta(Some(id), false)` | `{NOTES_META_LIVE} AND NotebookId='{id}' ORDER BY UpdatedTime DESC, rowid ASC` (`'` doubled). Direct children only; no subtree | lib.rs:392-408 |
| `notes_for(Tag)` → `list_notes_by_tag_meta(t)` | `{NOTES_META_LIVE} AND (',' \|\| Tags \|\| ',') LIKE ? ORDER BY UpdatedTime DESC, rowid ASC`, param `%,tag,%` | lib.rs:461-470 |

Tag counts (verbatim, `lib.rs:479-483`):
```sql
SELECT tag, COUNT(*) FROM (
     SELECT DISTINCT NoteId, trim(value) AS tag
     FROM notes, json_each('["' || replace(Tags, ',', '","') || '"]')
     WHERE IsTrash=0 AND LocalIsDelete=0 AND IsDeleted=0 AND Tags != ''
 ) GROUP BY tag ORDER BY tag
```
The `tags` table is not used for the mobile tag list.

**Notebook tree** (`nav::notebook_nodes`, `leanote-core/src/nav.rs:23-73`):
- Input `(id, title, parent, seq)` tuples; mobile passes `&Default::default()` for counts, so every `count` is 0.
- `parent.is_empty()` → root, else appended to `kids[parent]`. Roots and each kids list sorted by `Seq` ascending (`sort_by_key`, stable). Orphans (parent non-empty, no such notebook) are never visited.
- Depth-first: push node, then recurse children with `depth + 1`. No depth limit.
- Output `NavNode { id: String, title: String, count: i64, depth: u8 }` (`nav.rs:10-17`). Test fixture order: `Inbox(0), Work(0), Meetings(1), Deep(1), Reading(0)`.

Trash / reader queries exist (`list_trash_meta`: `{NOTES_META_COLS} WHERE IsTrash=1 ORDER BY UpdatedTime DESC, rowid ASC`, `lib.rs:420`; `get_note`: `{NOTES_LIVE_BASE} AND NoteId=?1`) but no mobile caller was found in the greps.

---

## 6. html2md (`leanote-core/src/html2md.rs`)

Public API: one function.
```rust
pub fn html_to_markdown(html: &str) -> String   // html2md.rs:32
```
It is `htmd` 0.7 (html5ever parse, default turndown-style writer) plus two handlers (`html2md.rs:17-30`): `u` → children text; `s`, `del`, `strike` → `~~{children}~~` (empty children → nothing). Failure → `""`.

Output, from the tests (`html2md.rs:37-119`):

| Input | Output |
|---|---|
| `<h1>a</h1>` … `<h6>` | `# a` … `###### c` (ATX, one space) |
| `<ul><li>one<ol><li>first</li>…` | `*   one` (bullet `*` + 3 spaces), nested `    1.  first`, `    2.  second` (4-space indent, `N.  `) |
| `<ol start="3">` | `3.  t` |
| table with thead/tbody | `\| Task  \| Owner \|`, `\| ----- \| ----- \|`, `\| write \| alice \|` (padded GFM cells) |
| `rowspan="2"` | repeated cells dropped, no row lost; `colspan` → single cell |
| `<a href="U">t</a>` | `[t](U)` |
| `<img src="U" alt="a">` | `![a](U)`; no alt → `![](U)` |
| `<strong>b</strong>`, `<em>i</em>`, `<code>c</code>` | `**b**`, `*i*`, `` `c` `` |
| `<s>s</s>`, `<u>u</u>` | `~~s~~`, `u` |
| `<pre><code class="language-rust">` | ```` ```rust ```` fence, content verbatim |
| `<blockquote><p>q</p></blockquote>` | `> quoted`; nested → `> > d` |
| `&amp;` | `\&` (literal `&` escaped) |
| `""` | `""` |
| `<p>unclosed <b>bold` | contains `**bold**` |

Not asserted by any test (exact bytes not found in the repo): `<br>` handling, horizontal rules, color/`style`/`font` spans (no handler, so by the htmd default they pass children through as plain text — [INFERENCE] from the absence of handlers), table cell padding widths beyond the examples, list marker spacing at depth ≥ 2.

Known lossy cases stated in source: underline dropped (`html2md.rs:9`); rowspan/colspan flattened (`:6-7`); other inline styles not handled.

Callers: `Store::convert_to_markdown` (`lib.rs:801-820`) writes `Content=md, Desc=plain_desc(md), Abstract=first 500 chars, IsMarkdown=1, IsDirty=1, UpdatedTime=now`; `search::plain_text` uses its own `strip_html`, not this module.