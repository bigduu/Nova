//! A local prediction is only a caption. Never turn its coordinates, action
//! scores or verification result into an input action or a task approval.
use super::{planning_frame, tr, Desktop, Window};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub(crate) async fn local_preview(
    pid: i32,
    id: u64,
    goal: &str,
    model: &str,
    cancel: CancellationToken,
) -> Result<String> {
    ensure!(
        !goal.trim().is_empty() && goal.chars().count() <= 2048,
        "expected a short local instruction"
    );
    let id_to_check = model.to_owned();
    tokio::task::spawn_blocking(move || crate::models::ready(&id_to_check)).await??;
    let mut desktop = Desktop::panel(pid, id, cancel).await?;
    desktop.check_pointer()?;
    let frame = planning_frame(&mut desktop, false).await?;
    desktop.check_pointer()?;
    let result = crate::models::predict(model, goal, &frame.jpeg).await?;
    desktop.check_pointer()?;
    caption(model, &result, frame.width, frame.height)
}

fn caption(model: &str, result: &Value, width: u32, height: u32) -> Result<String> {
    match model {
        "vlx" => {
            let score = result["stop_probability"]
                .as_f64()
                .context("missing VLX score")?;
            ensure!(
                (0.0..=1.0).contains(&score) && result["stop"] == (score >= 0.5),
                "invalid VLX prediction"
            );
            return Ok(if score >= 0.5 {
                tr(
                    "VLX · The screenshot suggests yes.",
                    "VLX · 从截图看，应该是。",
                )
            } else {
                tr(
                    "VLX · The screenshot suggests no.",
                    "VLX · 从截图看，应该不是。",
                )
            }
            .into());
        }
        "qwen" => {
            ensure!(
                result.get("invalid_output").is_none(),
                "invalid Qwen prediction"
            );
            if !result["found"].as_bool().context("missing Qwen result")? {
                return Ok(tr("Qwen · No target found.", "Qwen · 没有找到目标。").into());
            }
        }
        "dexter" => match result["status"].as_str() {
            Some("complete") => {
                return Ok(tr(
                    "Dexter · The goal appears complete.",
                    "Dexter · 从截图看，目标可能已经完成。",
                )
                .into())
            }
            Some("impossible") => {
                return Ok(tr(
                    "Dexter · No next step found.",
                    "Dexter · 没有找到可行的下一步。",
                )
                .into())
            }
            Some("in_progress") => {}
            _ => bail!("invalid Dexter status"),
        },
        _ => bail!("unknown local preview model"),
    }
    let x = result["x"].as_u64().context("missing x coordinate")?;
    let y = result["y"].as_u64().context("missing y coordinate")?;
    ensure!(
        x < u64::from(width) && y < u64::from(height),
        "point outside screenshot"
    );
    Ok(format!(
        "{} ({x}, {y}) px{}",
        tr("Preview · Screenshot position", "预览 · 截图中的位置"),
        tr(". No click sent.", "，未点击。")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn point_captions_are_bounded_and_ignore_model_actions() {
        let point = json!({"status":"in_progress","x":99,"y":24,"actions":[{"text":"untrusted"}]});
        let text = caption("dexter", &point, 100, 25).unwrap();
        assert!(text.contains("(99, 24)") && !text.contains("untrusted"));
        assert!(caption("dexter", &point, 99, 25).is_err());
        assert!(caption("dexter", &point, 100, 24).is_err());
        assert!(caption("qwen", &point, 100, 25).is_err());
        assert!(caption("qwen", &json!({"found":false}), 100, 25).is_ok());
        assert!(caption("qwen", &json!({"found":true,"x":0,"y":0}), 100, 25).is_ok());
        assert!(caption("qwen", &json!({"found":true,"x":-1,"y":0}), 100, 25).is_err());
        assert!(caption(
            "qwen",
            &json!({"found":false,"invalid_output":"bad"}),
            100,
            25
        )
        .is_err());
    }

    #[test]
    fn verifier_requires_a_matching_boolean_and_probability() {
        for (score, stop, valid) in [
            (0.5, true, true),
            (0.3, false, true),
            (0.2, true, false),
            (1.1, true, false),
        ] {
            let value = json!({"stop":stop, "stop_probability":score});
            assert_eq!(caption("vlx", &value, 1, 1).is_ok(), valid);
        }
    }
}
