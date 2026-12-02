use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::people;
use crate::wallet::tests::{call, scratch, sign_in, test_box};

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn tool_names(answer: &Value) -> Vec<String> {
    answer["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

fn text_of(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"].as_str().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ai_reads_castle_with_the_rights_of_whoever_signed_it_in() {
    let root = scratch();
    let st = test_box(&root);
    st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
    st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
    st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
    let owner = sign_in(&st, "owner", "owner-password-1").await;
    let mom = sign_in(&st, "mom", "mom-password-1").await;
    std::fs::create_dir_all(root.join(crate::PEOPLE_DIR).join("owner").join("Taxes 2026")).unwrap();

    // Nobody signed in: the door itself is shut.
    let a = call(&st, "POST", "/mcp", "", Some(rpc(1, "initialize", json!({ "protocolVersion": "2025-06-18" })))).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED);

    // Hello: the version asked for is spoken back, an unknown one gets the newest.
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(1, "initialize", json!({ "protocolVersion": "2025-03-26" })))).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text);
    assert_eq!(a.body["id"], 1);
    assert_eq!(a.body["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(a.body["result"]["serverInfo"]["name"], "castle");
    assert_eq!(a.cache, "no-store");
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(2, "initialize", json!({ "protocolVersion": "1999-01-01" })))).await;
    assert_eq!(a.body["result"]["protocolVersion"], "2025-06-18");

    // A notification gets no answer, only "accepted".
    let a = call(&st, "POST", "/mcp", &owner, Some(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))).await;
    assert_eq!(a.status, StatusCode::ACCEPTED);
    assert!(a.text.is_empty());

    // The owner sees every tool, each one marked as a read.
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(3, "tools/list", json!({})))).await;
    let names = tool_names(&a.body);
    assert_eq!(names, ["list_folder", "list_drives", "list_drive_folder", "search_names", "search_text", "search_drive_text", "calendar_upcoming", "list_phones", "phone_screen_words", "phone_tasks", "box_health"]);
    for tool in a.body["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    // A member is offered only what a member may use.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(3, "tools/list", json!({})))).await;
    assert_eq!(tool_names(&a.body), ["list_folder", "search_text", "calendar_upcoming"]);

    // The owner lists their own folder through the AI and gets what the app would.
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(4, "tools/call", json!({ "name": "list_folder", "arguments": { "path": "People/owner" } })))).await;
    assert_eq!(a.body["result"]["isError"], false, "{}", a.text);
    let listed: Value = serde_json::from_str(text_of(&a.body)).unwrap();
    assert!(listed.as_array().unwrap().iter().any(|n| n["name"] == "Taxes 2026"), "{listed}");
    let own = call(&st, "GET", "/list?path=People%2Fowner", &owner, None).await;
    assert_eq!(listed, own.body);

    // Mom's AI cannot see into the owner's folder, nor use an admin's tool even when it
    // asks for one it was not offered: the box's own check refuses it, and says why.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(5, "tools/call", json!({ "name": "list_folder", "arguments": { "path": "People/owner" } })))).await;
    assert_eq!(a.body["result"]["isError"], true, "{}", a.text);
    assert!(text_of(&a.body).starts_with("Castle answered 403"), "{}", a.text);
    assert!(!a.text.contains("Taxes 2026"));
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(6, "tools/call", json!({ "name": "box_health" })))).await;
    assert_eq!(a.body["result"]["isError"], true);
    assert!(text_of(&a.body).starts_with("Castle answered 403"), "{}", a.text);
    // A phone's screen is an admin's to read; a serial that is not one is refused before
    // adb is asked anything.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(8, "tools/call", json!({ "name": "phone_screen_words", "arguments": { "serial": "TEST28" } })))).await;
    assert!(text_of(&a.body).starts_with("Castle answered 403"), "{}", a.text);
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(9, "tools/call", json!({ "name": "phone_screen_words", "arguments": { "serial": "x; reboot" } })))).await;
    assert_eq!(a.body["result"]["isError"], true);
    assert!(text_of(&a.body).starts_with("Castle answered 400"), "{}", a.text);
    // A phone's tasks too: an admin's, and a bad serial is refused.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(10, "tools/call", json!({ "name": "phone_tasks", "arguments": { "serial": "TEST28" } })))).await;
    assert!(text_of(&a.body).starts_with("Castle answered 403"), "{}", a.text);
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(11, "tools/call", json!({ "name": "phone_tasks", "arguments": { "serial": "x; reboot" } })))).await;
    assert!(text_of(&a.body).starts_with("Castle answered 400"), "{}", a.text);
    let a = call(&st, "POST", "/mcp", &owner, Some(rpc(12, "tools/call", json!({ "name": "phone_tasks", "arguments": { "serial": "TEST28" } })))).await;
    assert_eq!(a.body["result"]["isError"], false, "{}", a.text);
    assert!(text_of(&a.body).contains("\"tasks\":[]"), "{}", a.text);
    // Her own calendar is hers to read.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(7, "tools/call", json!({ "name": "calendar_upcoming", "arguments": { "days": 14 } })))).await;
    assert_eq!(a.body["result"]["isError"], false, "{}", a.text);
    assert_eq!(text_of(&a.body), "[]");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_calls_are_told_what_is_wrong() {
    let root = scratch();
    let st = test_box(&root);
    let token = "t".repeat(64);

    let a = call(&st, "POST", "/mcp", &token, Some(rpc(1, "resources/list", json!({})))).await;
    assert_eq!(a.body["error"]["code"], -32601);
    let a = call(&st, "POST", "/mcp", &token, Some(rpc(2, "tools/call", json!({ "name": "delete_everything" })))).await;
    assert_eq!(a.body["error"]["code"], -32602);
    // A tool's own mistakes come back to the AI as a failed result it can correct.
    let a = call(&st, "POST", "/mcp", &token, Some(rpc(3, "tools/call", json!({ "name": "search_names", "arguments": { "q": "tax" } })))).await;
    assert_eq!(a.body["result"]["isError"], true);
    assert_eq!(text_of(&a.body), "search_names needs path");
    let a = call(&st, "POST", "/mcp", &token, Some(rpc(4, "tools/call", json!({ "name": "list_folder", "arguments": { "path": 7 } })))).await;
    assert_eq!(text_of(&a.body), "path must be text");
    let a = call(&st, "POST", "/mcp", &token, Some(rpc(5, "tools/call", json!({ "name": "calendar_upcoming", "arguments": { "days": -1 } })))).await;
    assert_eq!(text_of(&a.body), "days must be a whole number");
    let a = call(&st, "POST", "/mcp", &token, Some(rpc(6, "tools/call", json!({ "name": "box_health", "arguments": { "then": "delete" } })))).await;
    assert_eq!(text_of(&a.body), "box_health takes no then");
    // Several messages at once are refused, as MCP now asks.
    let a = call(&st, "POST", "/mcp", &token, Some(json!([rpc(7, "ping", json!({})), rpc(8, "ping", json!({}))]))).await;
    assert_eq!(a.status, StatusCode::BAD_REQUEST);
    assert_eq!(a.body["error"]["code"], -32600);
    let a = call(&st, "POST", "/mcp", &token, Some(rpc(9, "ping", json!({})))).await;
    assert_eq!(a.body["result"], json!({}));
}

/// Sends a message with headers of the test's choosing.
async fn raw(st: &crate::Shared, headers: &[(&str, &str)], body: &str) -> (StatusCode, String) {
    let mut req = Request::builder().method("POST").uri("/api/v1/mcp").header(header::HOST, "127.0.0.1");
    req = req.header(header::AUTHORIZATION, format!("Bearer {}", "t".repeat(64))).header(header::CONTENT_TYPE, "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = crate::router(st.clone(), None).oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_web_page_cannot_use_the_door_from_someones_browser() {
    let root = scratch();
    let st = test_box(&root);
    let ping = rpc(1, "ping", json!({})).to_string();
    let (status, _) = raw(&st, &[("origin", "https://evil.example")], &ping).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = raw(&st, &[("origin", "tauri://localhost")], &ping).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = raw(&st, &[], &ping).await;
    assert_eq!(status, StatusCode::OK);
    // A version this door does not speak, and a body that is not JSON.
    let (status, _) = raw(&st, &[("mcp-protocol-version", "1999-01-01")], &ping).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, text) = raw(&st, &[], "{not json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("-32700"), "{text}");
}

/// Search inside files finds words only in what the asker may open: Mom finds them in her
/// own encrypted space (opened with her key) and Shared, never in the owner's folder; the
/// owner never in Mom's. The same answer comes through the AI door.
#[tokio::test(flavor = "multi_thread")]
async fn search_inside_files_finds_only_what_the_person_may_open() {
    let root = scratch();
    let st = test_box(&root);
    st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
    st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
    std::fs::create_dir_all(root.join(crate::PEOPLE_DIR).join("mom")).unwrap();
    st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
    let owner = sign_in(&st, "owner", "owner-password-1").await;
    let mom = sign_in(&st, "mom", "mom-password-1").await;

    let owner_dir = root.join(crate::PEOPLE_DIR).join("owner");
    std::fs::create_dir_all(&owner_dir).unwrap();
    std::fs::write(owner_dir.join("cabin.txt"), "Cabin key under the blue pot").unwrap();
    std::fs::create_dir_all(root.join(crate::SHARED_DIR).join("Lists")).unwrap();
    std::fs::write(root.join(crate::SHARED_DIR).join("Lists").join("shopping.md"), "eggs\nBlue paint for the cabin door\n").unwrap();
    std::fs::write(root.join(crate::SHARED_DIR).join("cabin.jpg"), "cabin blue").unwrap();

    // Mom keeps a note in her own space: it is sealed on disk, so only her key reads it.
    let up = Request::builder()
        .method("PUT")
        .uri("/api/v1/upload?parent=People%2Fmom&name=note.txt")
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {mom}"))
        .body(Body::from("the cabin is blue inside too"))
        .unwrap();
    let res = crate::router(st.clone(), None).oneshot(up).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(!String::from_utf8_lossy(&std::fs::read(root.join("People/mom/note.txt")).unwrap()).contains("cabin"));

    let paths = |a: &crate::wallet::tests::Answer| -> Vec<String> {
        let mut p: Vec<String> = a.body["results"].as_array().unwrap().iter().map(|h| h["path"].as_str().unwrap().to_string()).collect();
        p.sort();
        p
    };
    let a = call(&st, "GET", "/find/text?q=CABIN%20blue", &mom, None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text);
    assert_eq!(paths(&a), ["People/mom/note.txt", "Shared/Lists/shopping.md"], "the picture is not read, the owner's folder not entered");
    assert_eq!(a.body["complete"], true);
    let shopping = a.body["results"].as_array().unwrap().iter().find(|h| h["name"] == "shopping.md").unwrap();
    assert_eq!(shopping["lines"], json!([{ "line": 2, "text": "Blue paint for the cabin door" }]));

    let a = call(&st, "GET", "/find/text?q=cabin%20blue", &owner, None).await;
    assert_eq!(paths(&a), ["People/owner/cabin.txt", "Shared/Lists/shopping.md"]);
    // A folder of someone else's is refused outright; a missing word is told.
    let a = call(&st, "GET", "/find/text?q=cabin&path=People%2Fowner", &mom, None).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);
    let a = call(&st, "GET", "/find/text?q=a", &mom, None).await;
    assert_eq!(a.status, StatusCode::BAD_REQUEST);
    // In one folder only.
    let a = call(&st, "GET", "/find/text?q=cabin&path=Shared", &owner, None).await;
    assert_eq!(paths(&a), ["Shared/Lists/shopping.md"]);

    // Through the AI door, with Mom's rights.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(1, "tools/call", json!({ "name": "search_text", "arguments": { "q": "cabin blue" } })))).await;
    assert_eq!(a.body["result"]["isError"], false, "{}", a.text);
    let found: Value = serde_json::from_str(text_of(&a.body)).unwrap();
    assert_eq!(found["results"].as_array().unwrap().len(), 2);
    assert!(!text_of(&a.body).contains("blue pot"));
    // Mom's AI may not search the box's drives.
    let a = call(&st, "POST", "/mcp", &mom, Some(rpc(2, "tools/call", json!({ "name": "search_drive_text", "arguments": { "q": "cabin", "path": "/" } })))).await;
    assert_eq!(a.body["result"]["isError"], true);
    assert!(text_of(&a.body).starts_with("Castle answered 403"), "{}", a.text);
}

#[test]
fn query_values_are_encoded_whole() {
    assert_eq!(super::encode("Taxes 2026/é&x=1"), "Taxes%202026%2F%C3%A9%26x%3D1");
    assert_eq!(super::encode("a-b_c.d~"), "a-b_c.d~");
}
