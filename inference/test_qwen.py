from importlib.util import find_spec
import io
import json
import unittest
from unittest.mock import patch

if __package__:
    from .qwen import _point
    from . import worker
else:
    from qwen import _point
    import worker


class Points(unittest.TestCase):
    def test_normalization(self):
        self.assertEqual(_point("[500, 720]", (801, 601)), {"found": True, "x": 400, "y": 432})
        self.assertEqual(_point("[1000,0]", (800, 600)), {"found": True, "x": 799, "y": 0})

    def test_absent(self):
        self.assertEqual(_point("null", (600, 480)), {"found": False})

    def test_untrusted_response(self):
        for bad in ["[1,true]", "[0, 1001]", "[1]", "click(3, 4)", "[[3,4]]", "[0.5, -1]"]:
            with self.assertRaises(ValueError):
                _point(bad, (1280, 720))


@unittest.skipUnless(find_spec("PIL"), "Nova inference runtime")
class Live(unittest.TestCase):
    def test_two_text_turns_load_once_and_omit_inputs_and_errors(self):
        def predict(image, goal, *, on_text):
            self.assertIsNone(image)
            if goal == "private input":
                raise ValueError(goal)
            on_text("你")
            on_text("好")

        lines = b'{"chat":"one"}\n{"chat":"two"}\n{"chat":"private input"}\n'
        stdin = io.TextIOWrapper(io.BytesIO(lines))
        output = io.StringIO()
        with patch.object(worker, "load", create=True, return_value=predict) as load, \
             patch("sys.argv", ["python", "qwen", "/snapshot", "--live"]), \
             patch("sys.stdin", stdin), patch("sys.stdout", output), patch.dict("os.environ"):
            worker._nova_main()

        load.assert_called_once()
        self.assertEqual([json.loads(line) for line in output.getvalue().splitlines()],
                         [{"delta": "你"}, {"delta": "好"}, {"done": True}] * 2 +
                         [{"error": "ValueError"}])
