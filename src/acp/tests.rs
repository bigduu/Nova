use super::*;

#[tokio::test]
async fn untrusted_paths_or_empty_prompts_do_not_start_a_peer() {
    assert!(run("./agent", &[], "go", |_| {}).await.is_err());
    assert!(run("agent", &[], "go", |_| {}).await.is_err());
    assert!(run("agent", &[], " ", |_| {}).await.is_err());
}

#[cfg(unix)]
mod stdio {
    use super::*;
    use std::sync::Mutex;

    // A real subprocess exercises framing, concurrent peer requests,
    // credentials isolation, and cancellation independently of other apps.
    const PYTHON: &str = "/usr/bin/python3";
    const PEER: &str = r#"
import json, os, sys
def receive(method=None):
    obj = json.loads(input())
    assert obj['jsonrpc'] == '2.0'
    if method: assert obj['method'] == method
    return obj
def emit(**obj):
    print(json.dumps(dict(jsonrpc='2.0',**obj)), flush=True)
def update(kind, **extra):
    emit(method='session/update', params=dict(sessionId=sid,update=dict(sessionUpdate=kind,**extra)))
def chunk(text,kind='agent_message_chunk'):
    update(kind,content=dict(type='text',text=text))
mode = sys.argv[1]
assert not any(k.endswith('_KEY') or k.endswith('_TOKEN') for k in os.environ)
first = receive('initialize')
assert first['params']['protocolVersion']==1
assert first['params']['clientCapabilities']=={}
emit(id=first['id'], result=dict(protocolVersion=2 if mode=='version' else 1, agentCapabilities={}))
new = receive('session/new')
assert new['params']['mcpServers']==[]
assert os.path.samefile(new['params']['cwd'],os.getcwd())
assert os.path.samefile(os.environ['HOME'],os.getcwd())
sid = 's123'
emit(id=new['id'],result=dict(sessionId=sid))
msg = receive('session/prompt')
assert msg['params']==dict(sessionId=sid,prompt=[dict(type='text',text='hello\n世界')])
if mode=='stop':
    chunk('working')
    assert receive('session/cancel') == dict(jsonrpc='2.0',method='session/cancel',params=dict(sessionId=sid))
    with open(sys.argv[2], 'w') as f: f.write(os.getcwd())
    emit(id=msg['id'],result=dict(stopReason='cancelled'))
elif mode=='oversize':
    print('x'*140000)
elif mode=='mismatch':
    sid = 'foreign'
    chunk('not displayed')
elif mode=='error':
    emit(id=msg['id'],error=dict(code=-32603,message='sensitive'))
else:
    for method in ['fs/read_text_file','terminal/create','session/request_permission']:
        emit(id='r',method=method,params=dict(sessionId=sid))
        response=receive()
        assert response['id']=='r'
        if method=='session/request_permission':
            assert response['result']==dict(outcome=dict(outcome='cancelled'))
        else:
            assert response['error']['code']==-32601
    update('plan',entries=[dict(content='Review',status='in_progress',priority='high')])
    chunk('internal','agent_thought_chunk')
    chunk('Hi')
    chunk('\x1b\u202e!')
    emit(id=msg['id'],result=dict(stopReason='max_tokens' if mode=='truncated' else 'end_turn'))
"#;

    fn args(mode: &str) -> Vec<String> {
        ["-I", "-u", "-c", PEER, mode].map(str::to_owned).to_vec()
    }

    #[tokio::test]
    async fn displays_plan_and_answer_only_and_never_grants_peer_requests() {
        let seen = Mutex::new(Vec::new());
        let answer = run(PYTHON, &args("ok"), "hello\n世界", |text| {
            seen.lock().unwrap().push(text);
        })
        .await
        .unwrap();
        assert_eq!(answer, "Hi!");
        assert_eq!(seen.into_inner().unwrap(), ["◉ Review", "Hi", "Hi!"]);
    }

    #[tokio::test]
    async fn rejects_invalid_or_incomplete_turns_without_exposing_peer_errors() {
        for mode in ["version", "mismatch", "error", "truncated", "oversize"] {
            let error = run(PYTHON, &args(mode), "hello\n世界", |text| {
                assert_ne!(text, "not displayed");
            })
            .await
            .unwrap_err();
            assert!(!format!("{error:#}").contains("sensitive"));
        }
    }

    #[tokio::test]
    async fn dropping_a_turn_cancels_it_and_reclaims_its_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("cancelled");
        let mut args = args("stop");
        args.push(marker.to_str().unwrap().to_owned());
        let ready = tokio::sync::Notify::new();
        {
            let task = run(PYTHON, &args, "hello\n世界", |_| ready.notify_one());
            tokio::select! {
                _ = ready.notified() => (),
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("peer not ready"),
                result = task => panic!("premature completion: {result:?}"),
            }
        }
        timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(dir) = std::fs::read_to_string(&marker) {
                    if !dir.is_empty() && !Path::new(&dir).exists() {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
}
