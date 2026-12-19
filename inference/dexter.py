"""Local, single-screenshot Dexter-1 predictions without a server or mouse access."""

from __future__ import annotations

import io
import math
import os
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from PIL import Image


def _cursor(size: tuple[int, int], cursor: tuple[float, float] | None) -> list[float]:
    if cursor is None:
        return [0.5, 0.5, 0.0, 0.0, 0.0]
    x, y = cursor
    width, height = size
    if not (0 <= x < width and 0 <= y < height):
        raise ValueError("cursor must be inside the screenshot in pixels")
    return [x / width, y / height, 0.0, 0.0, 0.0]


def _point(size: tuple[int, int], x: float, y: float) -> dict:
    # Dexter normalizes by the full width and height. The edge at 1 is inclusive.
    if not (0 <= x <= 1 and 0 <= y <= 1):
        raise ValueError("invalid normalized Dexter point")
    w, h = size
    return {"x": min(round(x * w), w - 1), "y": min(round(y * h), h - 1)}


def _prediction(size, result, status: str) -> dict:
    probabilities = dict(zip(
        ("in_progress", "complete", "impossible"), map(float, result.task_status), strict=True
    ))
    if not all(0 <= p <= 1 for p in probabilities.values()):
        raise ValueError("invalid Dexter task probabilities")
    actions = []
    for x, y, left, right, scroll in result.actions.tolist():
        if not all(map(math.isfinite, (left, right, scroll))):
            raise ValueError("invalid Dexter button or scroll prediction")
        actions.append({**_point(size, x, y), "left": left, "right": right, "scroll": scroll})
    return {
        **_point(size, *result.pointer_xy),
        "status": "in_progress" if status == "none" else status,
        "status_probabilities": probabilities,
        "actions": actions,
    }


def load(path: Path, device: str = "mlx"):
    """Load the pinned local checkpoint once. Calls run synchronously in one worker."""
    if device != "mlx":
        raise ValueError("Dexter requires the Apple Silicon MLX backend")
    os.environ["HF_HUB_OFFLINE"] = "1"
    import mlx.core as mx
    import torch
    from dexter_model.episode import PixelSize, format_task_prompt
    from dexter_server.config import CAPTURE_SIZES, PROMPT_DEVICE
    from dexter_server.mlx_runner import MlxRunner
    from dexter_server.runner import ServedSizes, require_model_dir
    from dexter_server.session import ConnectionState, JpegFrame, Observation, decide_step_status
    from vla_client.config import JPEG_QUALITY

    # MLX runs the vision and language backbone, PyTorch runs small CPU heads.
    torch.set_num_threads(1)
    # Do file-backed conversion before any Metal submission. External storage
    # can stall long enough for the command buffer watchdog to abort the GPU.
    with mx.stream(mx.cpu):
        runner = MlxRunner.load(require_model_dir(path), mx.bfloat16, CAPTURE_SIZES)

    def predict(image: Image.Image, instruction: str, cursor: tuple[float, float] | None = None,
                *, max_predictions: int = 2):
        if type(max_predictions) is not int or not 1 <= max_predictions <= 4:
            raise ValueError("max_predictions must be between 1 and 4")
        if not instruction.strip():
            raise ValueError("Dexter requires a short instruction")
        position = _cursor(image.size, cursor)
        prompt = format_task_prompt(instruction.strip(), PROMPT_DEVICE, *image.size)
        # The local MLX path accepts dynamic grids. Register this exact capture size
        # so the native image processor preserves aspect ratio and screen coordinates.
        runner.sizes = ServedSizes(runner.pipeline, (PixelSize(*image.size),))
        runner.served = runner.sizes.served
        frame = io.BytesIO()
        image.convert("RGB").save(frame, "JPEG", quality=JPEG_QUALITY)
        jpeg = JpegFrame(frame.getvalue(), (image.height, image.width))

        # A standalone screenshot is the first observation of a fresh session.
        # Dexter itself pads the two-frame window and its stationary cursor history.
        state = ConnectionState(runner.checkpoint, prompt)
        state.begin("nova")
        state.observe(Observation("nova", jpeg, position, 0, 0.0, True))
        # A single motor prediction can stop short of a distant target.
        # Simulate only motion on this unchanged image, never a button or scroll.
        trajectory = []
        frame_id = 0
        for _ in range(max_predictions):
            call = state.take_call()
            if call is None:
                raise RuntimeError("Dexter could not build the observation")
            result = runner.run(call.fire)
            status = decide_step_status(result.task_status).value
            step = _prediction(image.size, result, status)
            trajectory.append(step)
            if step["status"] != "in_progress" or len(trajectory) == max_predictions:
                break
            actions = result.actions.tolist()
            if not actions or any(max(left, right, abs(scroll)) >= 0.5
                                  for _, _, left, right, scroll in actions):
                break
            for i, (x, y, *_) in enumerate(actions):
                frame_id += 1
                state.observe(Observation(
                    "nova", jpeg, [x, y, 0.0, 0.0, 0.0], frame_id,
                    frame_id / runner.checkpoint.control_hz, i == len(actions) - 1,
                ))
        return {**trajectory[-1], "predictions": len(trajectory), "prior_steps": trajectory[:-1]}

    return predict
