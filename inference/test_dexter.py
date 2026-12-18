"""Offline checks for Dexter's screenshot coordinates and action preview."""

from importlib.util import find_spec
import json
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from .dexter import _cursor, _prediction, load
else:
    from dexter import _cursor, _prediction, load


class DexterTest(unittest.TestCase):
    def test_initial_history(self):
        self.assertEqual(_cursor((300, 200), None), [0.5, 0.5, 0, 0, 0])
        self.assertEqual(_cursor((300, 200), (75, 10)), [0.25, 0.05, 0, 0, 0])
        for point in [(-1, 2), (300, 10), (4, 200), (float("nan"), 5)]:
            with self.assertRaises(ValueError):
                _cursor((300, 200), point)

    @unittest.skipUnless(find_spec("dexter_server") and find_spec("mlx"), "Dexter MLX runtime")
    def test_static_observation_uses_pinned_runtime_without_weights(self):
        from dexter_model.episode import ImagePipeline, NativeFrameSpec
        from dexter_server.runner import ServerConfig
        from PIL import Image

        checkpoint = ServerConfig(
            n_history_cursor_states=60, input_frame_stride_ms=200, chunk_size=4,
            history_stride=1, action_offset=2, control_hz=30, action_dim=5, click_hold_ms=50,
        )
        pipeline = ImagePipeline.build(NativeFrameSpec(32, 65536, 518400, 224, 672))

        history = []

        def predict(fire):
            self.assertEqual(fire.task, "Device: pc. Screen: 960x640. Task: Click Search")
            self.assertEqual(len(fire.jpegs), 2)
            self.assertEqual(fire.jpegs[0], fire.jpegs[1])
            history.append(fire.states)
            if len(history) == 1:
                self.assertEqual(fire.states, [[0.25, 0.5, 0, 0, 0]] * 60)
            else:
                self.assertEqual(fire.states[-1][:2], [0.5, 0.5])
            return SimpleNamespace(
                pointer_xy=(0.5, 0.5),
                task_status=(0.95, 0.02, 0.03) if len(history)==1 else (0.03, 0.02, 0.95),
                actions=SimpleNamespace(tolist=lambda: [[0.5, 0.5, 0, 0, 0]] * 4),
            )

        runner = SimpleNamespace(pipeline=pipeline, checkpoint=checkpoint, run=predict)
        with patch("dexter_server.runner.require_model_dir"), patch(
            "dexter_server.mlx_runner.MlxRunner.load", return_value=runner
        ):
            preview = load(Path("."))(Image.new("RGB", (960, 640)), "Click Search", (240, 320))
        self.assertEqual(preview["status"], "impossible")
        self.assertEqual(preview["predictions"], 2)
        self.assertEqual(preview["prior_steps"][0]["status"], "in_progress")

    def test_pixel_boundaries_and_mouse_states(self):
        result = SimpleNamespace(
            pointer_xy=(1, 0.5),
            task_status=(0.6, 0.4, 0.0),
            actions=SimpleNamespace(tolist=lambda: [[0.25, 1, 0, 1, -1]] * 4),
        )
        preview = _prediction((1600, 900), result, "none")
        self.assertEqual((preview["x"], preview["y"]), (1599, 450))
        self.assertEqual(preview["status"], "in_progress")
        self.assertEqual(preview["status_probabilities"]["complete"], 0.4)
        self.assertEqual(preview["actions"], [
            {"x": 400, "y": 899, "left": 0, "right": 1, "scroll": -1}
        ] * 4)
        json.dumps(preview, allow_nan=False)
        result.pointer_xy = (float("nan"), 0.5)
        with self.assertRaises(ValueError):
            _prediction((1600, 900), result, "none")


if __name__ == "__main__":
    unittest.main()
