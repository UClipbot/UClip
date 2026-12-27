use super::*;
use crate::ai::{AiConfig, AiProvider, AiService, Reply};
use std::fs;

// Exercise the actual stdio launcher on Windows as well as Unix. The fixture
// never talks to a provider and fails if a prompt is replayed via exec.
fn fixture(dir: &Path) -> AiConfig {
    #[cfg(windows)]
    let path = dir.join("codex.cmd");
    #[cfg(unix)]
    let path = dir.join("codex");
    #[cfg(windows)]
    fs::write(&path, "@echo off\r\nnode \"%~dp0fixture.cjs\" %*\r\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &path,
            "#!/bin/sh\nexec node \"$(dirname \"$0\")/fixture.cjs\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(dir.join("fixture.cjs"), r#"
const {appendFileSync}=require('node:fs');
const assert=require('node:assert/strict');
const log=m=>appendFileSync(__dirname+'/calls',m+'\n');
const send=frame=>console.log(JSON.stringify(frame));
log(process.argv[2]);
assert.equal(process.argv[2],'app-server');
assert(process.argv.includes('stdio://'));
assert(process.argv.includes('features.hooks=false'));
let n=0, threadId;
require('node:readline').createInterface({input:process.stdin}).on('line', line=>{
  const {id, method, params:p}=JSON.parse(line);
  const ok=result=>send({id,result});
  switch(method) {
    case 'initialize': return ok({});
    case 'initialized': return;
    case 'config/read': return ok({config:{model:'private',model_reasoning_effort:'xhigh',mcp_servers:{local:{enabled:true}}}});
    case 'model/list': return ok({data:[{id:'standard',isDefault:true,defaultReasoningEffort:'low'}]});
    case 'thread/start':
      assert.equal(p.config.mcp_servers.local.enabled,false);
      assert.equal(p.config.model_reasoning_effort,'low');
      assert.equal(p.model,'standard');
      assert.equal(p.sandbox,'read-only');
      assert.equal(p.approvalPolicy,'never');
      assert(p.ephemeral);
      threadId = 'thread-'+(++n);
      log(threadId);
      return ok({thread:{id:threadId,ephemeral:true},sandbox:{type:'readOnly'},approvalPolicy:'never',modelProvider:'openai'});
    case 'thread/unsubscribe': return ok({status:'unsubscribed'});
    case 'turn/start': {
      const turnId='turn-'+n, prompt=p.input[0].text;
      assert.equal(p.threadId,threadId);
      log('turn');
      ok({turn:{id:turnId}});
      if(prompt.endsWith('disconnect'))process.exit(1);
      const emit=(method,extra)=>send({method,params:{threadId,turnId,...extra}});
      const item={type:'agentMessage',id:'a',phase:'final_answer'};
      emit('item/started',{item});
      emit('item/agentMessage/delta',{threadId:'wrong',itemId:'a',delta:'unrelated'});
      emit('item/agentMessage/delta',{turnId:'wrong',itemId:'a',delta:'unrelated'});
      emit('item/agentMessage/delta',{itemId:'wrong',delta:'unrelated'});
      const text=prompt.endsWith('tool') ? '{"kind":"tool","name":"search_history","arguments":{"query":"private"}}' : '{"kind":"text","text":"hello"}';
      for(const delta of text)emit('item/agentMessage/delta',{itemId:'a',delta});
      if(prompt.endsWith('block'))return;
      emit('item/completed',{item:{...item,text}});
      emit('turn/completed',{turn:{id:turnId,status:'completed'}});
      return;
    }
    default: throw new Error(method);
  }
});
"#).unwrap();
    AiConfig {
        allow_scripts: false,
        enabled: true,
        provider: AiProvider::Codex,
        cli_path: path.to_string_lossy().into_owned(),
        model: String::new(),
        base_url: String::new(),
        api_key: None,
        reasoning_effort: None,
        test_timeout_seconds: 10,
    }
}

#[tokio::test]
async fn reuses_process_with_isolated_threads_and_does_not_replay_failed_turns() {
    let dir = tempfile::tempdir().unwrap();
    let svc = AiService::open(dir.path());
    let cfg = fixture(dir.path());
    let revision = svc.save(cfg.clone()).unwrap().revision;
    let partial = Mutex::new(String::new());
    let send = |event: StreamEvent<'_>| {
        if let StreamEvent::Delta(s) = event {
            partial.lock().unwrap().push_str(s);
        }
    };
    let run = |s: &str| {
        svc.generate_streamed(
            "id".into(),
            revision.clone(),
            s.into(),
            vec![],
            None,
            vec![],
            None,
            async { Ok(None) },
            Some(&send),
        )
    };
    assert_eq!(run("hello").await, Ok(Reply::Text("hello".into())));
    assert_eq!(*partial.lock().unwrap(), "hello");
    partial.lock().unwrap().clear();
    assert!(matches!(run("tool").await, Ok(Reply::Search(_))));
    assert!(partial.lock().unwrap().is_empty());
    assert_eq!(run("disconnect").await, Err(AiError::Truncated));
    assert_eq!(
        fs::read_to_string(dir.path().join("calls")).unwrap(),
        "app-server\nthread-1\nturn\nthread-2\nturn\nthread-3\nturn\n"
    );
    let (reply, ()) = tokio::join!(run("block"), async {
        // The preview must arrive while the turn is still pending.
        timeout(Duration::from_secs(8), async {
            while *partial.lock().unwrap() != "hello" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        svc.cancel("id").unwrap();
    });
    assert_eq!(reply, Err(AiError::Cancelled));
    assert_eq!(run("again").await, Ok(Reply::Text("hello".into())));
    assert!(lock_unpoisoned(&svc.codex.0).server.is_some());
    svc.save(cfg).unwrap();
    assert!(lock_unpoisoned(&svc.codex.0).server.is_none());
    assert_eq!(
        fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .matches("app-server")
            .count(),
        3
    );
}

#[test]
fn only_current_turn_public_summaries_are_activity_events() {
    let mut answer = Answer::default();
    let labels = Mutex::new(Vec::new());
    let send = |event: StreamEvent<'_>| {
        let text = match event {
            StreamEvent::Stage(s) | StreamEvent::Summary(s) => s,
            StreamEvent::Delta(_) => panic!("summary became an answer"),
        };
        labels.lock().unwrap().push(text.to_owned());
    };
    for (method, turn) in [
        ("item/started", "current"),
        ("item/reasoning/summaryTextDelta", "other"),
        ("item/reasoning/textDelta", "current"),
        ("item/reasoning/summaryTextDelta", "current"),
    ] {
        let event = json!({"method":method, "params":{
            "threadId":"thread", "turnId":turn, "item":{"type":"reasoning"}, "delta":"public summary"
        }});
        answer
            .consume(
                &event,
                "thread",
                "current",
                ChatMode::WithTools,
                32,
                Some(&send),
            )
            .unwrap();
    }
    assert_eq!(*labels.lock().unwrap(), ["thinking", "public summary"]);
}

#[test]
fn ignores_commentary_and_requires_success_and_a_complete_answer() {
    let mut answer = Answer::default();
    let send = |_: StreamEvent<'_>| panic!("not an answer");
    let mut next = |method: &str, payload: Value| {
        let mut params = payload;
        params["threadId"] = json!("thread");
        params["turnId"] = json!("turn");
        answer.consume(
            &json!({"method":method,"params":params}),
            "thread",
            "turn",
            ChatMode::PlainText,
            10,
            Some(&send),
        )
    };
    let comment =
        json!({"item":{"id":"c","type":"agentMessage","phase":"commentary","text":"private"}});
    assert_eq!(next("item/started", comment.clone()), Ok(None));
    assert_eq!(
        next(
            "item/agentMessage/delta",
            json!({"itemId":"c","delta":"private"})
        ),
        Ok(None)
    );
    assert_eq!(next("item/completed", comment), Ok(None));
    assert_eq!(
        next(
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed"}})
        ),
        Err(AiError::Truncated)
    );
    assert_eq!(
        next(
            "turn/completed",
            json!({"turn":{"id":"turn","status":"failed"}})
        ),
        Err(AiError::CliFailed)
    );
    assert_eq!(
        next("item/started", json!({"item":{"type":"commandExecution"}})),
        Err(AiError::CliFailed)
    );
    assert_eq!(
        next(
            "item/started",
            json!({"item":{"type":"agentMessage","id":"answer","phase":"final_answer"}})
        ),
        Ok(None)
    );
    assert_eq!(
        next(
            "item/agentMessage/delta",
            json!({"itemId":"answer","delta":"12345678901"})
        ),
        Err(AiError::Limit)
    );
}
