import unittest

from qwen import _point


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
