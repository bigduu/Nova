#![cfg(target_os = "macos")]

use super::*;

#[tokio::test]
#[ignore = "set NOVA_TEST_JIANDU to the absolute path of a trusted Jiandu 0.9+ executable"]
async fn real_jiandu_verified_session_replay() -> Result<()> {
    const PLAN: &str = r#"{"action":"plan","buttons":["Next","Finish"]}"#;
    let dir = tempfile::tempdir()?;
    let binary = std::env::var_os("NOVA_TEST_JIANDU").context("NOVA_TEST_JIANDU")?;
    let (port, calls) = host(vec![VISION, PLAN]).await;
    let mut opts = Options {
        port: Some(port),
        jiandu: Some(binary.into()),
        routines_dir: Some(dir.path().into()),
        goal: "Complete the setup wizard".into(),
        expect: Some("Success".into()),
        max_steps: 2,
        ..options()
    };
    let mut first = Fake::default();
    session(&opts, &mut first, &b"yes\nyes\n"[..]).await?;
    assert_eq!(first.inputs, 2);
    assert_eq!(calls.lock().unwrap().len(), 2);

    // This wording cannot be resolved by the local imperative parser. A new
    // session must reconstruct both steps through the real Jiandu pipe.
    opts.port = None;
    opts.local_only = true;
    let mut replay = Fake::default();
    session(&opts, &mut replay, &b"yes\nyes\n"[..]).await?;
    assert_eq!((replay.inputs, replay.observations), (2, 4));

    for (mut window, answers, dispatched) in [
        (Fake::default(), "no\n", 0),
        (Fake::default(), "yes\nno\n", 1),
        (
            Fake {
                stale: true,
                ..Fake::default()
            },
            "yes\nyes\n",
            0,
        ),
        (
            Fake {
                changed_label: true,
                ..Fake::default()
            },
            "yes\nyes\n",
            0,
        ),
        // Same pixels and labels, different application at confirmation.
        (
            Fake {
                changed_scope: true,
                ..Fake::default()
            },
            "yes\nyes\n",
            0,
        ),
    ] {
        assert!(session(&opts, &mut window, answers.as_bytes())
            .await
            .is_err());
        assert_eq!(window.inputs, dispatched);
    }

    // A different application from the outset must miss before any capture.
    let mut other = Fake {
        changed_scope: true,
        observations: 2,
        ..Fake::default()
    };
    assert!(session(&opts, &mut other, &b"yes\nyes\n"[..])
        .await
        .is_err());
    assert_eq!((other.inputs, other.observations), (0, 2));

    // Even two approved clicks are insufficient without native confirmation.
    // Neither failure nor a model-only success may seed a new routine.
    for (status, reply, ok) in [
        ("Missing", r#"{"action":"stop"}"#, false),
        ("Unverified", r#"{"action":"done"}"#, true),
    ] {
        let (port, calls) = host(vec![VISION, PLAN, reply]).await;
        opts.expect = Some(status.into());
        opts.local_only = false;
        opts.port = Some(port);
        let mut window = Fake::default();
        assert_eq!(
            session(&opts, &mut window, &b"yes\nyes\n"[..])
                .await
                .is_ok(),
            ok
        );
        assert_eq!(window.inputs, 2);
        assert_eq!(calls.lock().unwrap().len(), 3);
        opts.port = None;
        opts.local_only = true;
        let mut retry = Fake::default();
        assert!(session(&opts, &mut retry, &b"yes\nyes\n"[..])
            .await
            .is_err());
        assert_eq!((retry.inputs, retry.observations), (0, 0));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires a trusted NOVA_TEST_JIANDU and the pinned ~/.bamboo MiniLM pack"]
async fn real_jiandu_similar_goals_require_explicit_reuse_before_each_approval() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let binary: std::path::PathBuf = std::env::var_os("NOVA_TEST_JIANDU")
        .context("NOVA_TEST_JIANDU")?
        .into();
    let mut opts = Options {
        jiandu: Some(binary.clone()),
        routines_dir: Some(dir.path().into()),
        goal: "Create Meeting".into(),
        expect: Some("Success".into()),
        max_steps: 2,
        similar_routines: true,
        local_only: true,
        ..options()
    };
    let store = routines::Store::new(&binary, dir.path(), "fixture", &opts.goal, "Success")?;
    let vector = semantic::Embedding::for_goal(&opts).await?;
    store
        .save(&["Next".into(), "Finish".into()], Some(&vector))
        .await?;
    opts.goal = "安排会议".into();
    for (answers, ok, presses) in [
        ("yes\nyes\n", false, 0),
        ("reuse\nno\n", false, 0),
        ("reuse\nyes\nyes\n", true, 2),
    ] {
        let mut window = Fake::default();
        let result = session(&opts, &mut window, answers.as_bytes()).await;
        assert_eq!(result.is_ok(), ok, "{result:?}");
        assert_eq!(window.inputs, presses);
    }
    // A suggestion never creates an automatic alias.
    let other = routines::Store::new(&binary, dir.path(), "fixture", &opts.goal, "Success")?;
    assert!(other.lookup().await?.is_none());

    // Even an altered exact record cannot override an explicit button.
    opts.goal = "click Next".into();
    opts.similar_routines = false;
    opts.execute = false;
    let altered = routines::Store::new(&binary, dir.path(), "fixture", &opts.goal, "Success")?;
    altered.save(&["Missing".into()], None).await?;
    let mut window = Fake::default();
    session(&opts, &mut window, &b""[..]).await?;
    assert_eq!(window.inputs, 0);
    Ok(())
}
