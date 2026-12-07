//! Повний цикл агента проти фальшивого сервера API (без мережі і без ключа).
use er_agent::*;
use er_core::*;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn sse(blocks: &[serde_json::Value], stop: &str) -> String {
    let mut out = String::new();
    let mut ev = |v: serde_json::Value| out.push_str(&format!("event: {}\ndata: {}\n\n", v["type"].as_str().unwrap(), v));
    ev(json!({"type":"message_start","message":{"usage":{"input_tokens":1000,"output_tokens":1}}}));
    for (i, b) in blocks.iter().enumerate() {
        if b["type"] == "tool_use" {
            ev(json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":b["id"],"name":b["name"],"input":{}}}));
            ev(json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json": b["input"].to_string()}}));
        } else {
            ev(json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
            ev(json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text": b["text"]}}));
        }
        ev(json!({"type":"content_block_stop","index":i}));
    }
    ev(json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":200}}));
    ev(json!({"type":"message_stop"}));
    out
}

#[tokio::test]
async fn agent_edits_timeline_through_tools() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
    let b2 = bodies.clone();
    tokio::spawn(async move {
        let script = vec![
            sse(&[json!({"type":"text","text":"Беру перші 4 секунди."}),
                  json!({"type":"tool_use","id":"tu1","name":"propose_plan","input":{"steps":["Взяти 0–4 с","Додати титр"]}})], "tool_use"),
            sse(&[json!({"type":"tool_use","id":"tu2","name":"add_clip","input":{"track_id":"t1","asset_id":"m4","source_start_sec":0.0,"source_end_sec":4.0}}),
                  json!({"type":"tool_use","id":"tu3","name":"add_text","input":{"start_sec":0.0,"duration_sec":2.0,"text":"Привіт"}})], "tool_use"),
            sse(&[json!({"type":"tool_use","id":"tu4","name":"finish","input":{"summary":"Готово: 4 с"}})], "tool_use"),
        ];
        for body in script {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 1 << 20];
            let mut n = 0;
            // читаємо заголовки + тіло за Content-Length
            loop {
                n += sock.read(&mut buf[n..]).await.unwrap();
                let s = String::from_utf8_lossy(&buf[..n]);
                if let Some(h) = s.find("\r\n\r\n") {
                    let len: usize = s[..h].lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if n >= h + 4 + len {
                        b2.lock().unwrap().push(serde_json::from_slice(&buf[h + 4..h + 4 + len]).unwrap());
                        break;
                    }
                }
            }
            let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body);
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let mut project = Project::new("test");
    project.media.push(MediaAsset { id: "m4".into(), path: "/x.mp4".into(), name: "x.mp4".into(), duration: Time::from_secs(10.0), has_video: true, has_audio: true, width: 1920, height: 1080, analysis: Default::default() });
    let editor = Arc::new(Mutex::new(Editor::new(project)));
    let client = ClaudeClient::new("sk-ant-test").unwrap().with_url(format!("http://{addr}/v1/messages"));
    let cfg = AgentConfig { mode: RunMode::ApprovePlan, step_delay_ms: 0, describe_scenes: false, ..Default::default() };
    let mut h = spawn(&tokio::runtime::Handle::current(), client, editor.clone(), "Зроби коротке відео".into(), cfg);

    let mut finished = None;
    let mut saw_plan = false;
    while let Some(ev) = h.events.recv().await {
        match ev {
            AgentEvent::Plan(steps) => {
                saw_plan = true;
                assert_eq!(steps.len(), 2);
                h.replies.send(UserReply::Approve).unwrap();
            }
            AgentEvent::Finished(s) => {
                finished = Some(s);
                break;
            }
            AgentEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    assert!(saw_plan);
    assert_eq!(finished.as_deref(), Some("Готово: 4 с"));
    let ed = editor.lock().unwrap();
    assert_eq!(ed.project.duration(), Time::from_secs(4.0));
    assert_eq!(ed.project.tracks[2].clips.len(), 1);
    assert_eq!(ed.run_steps(h.run), 2);
    let bodies = bodies.lock().unwrap();
    // Друга відповідь містить погодження плану, третя — результати двох інструментів одним повідомленням.
    let last = bodies[2]["messages"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["content"].as_array().unwrap().len(), 2);
    assert_eq!(bodies[0]["thinking"]["type"], "adaptive");
    assert!(bodies[0]["tools"].as_array().unwrap().len() > 20);
}
