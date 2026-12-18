"""VLX input and decision tests without a checkpoint, network, or desktop."""
import unittest
from types import SimpleNamespace

import vlx


class VLXTest(unittest.TestCase):
    def test_order_and_control_tokens(self):
        def format_prompt(messages, **options):
            self.assertFalse(options["enable_thinking"])
            parts = messages[1]["content"]
            self.assertEqual([p["type"] for p in parts], ["image", "image", "text"])
            return parts[-1]["text"]

        processor = SimpleNamespace(apply_chat_template=format_prompt)
        text = vlx._prompt(processor, "关闭弹窗", "Is the dialog gone?", 2)
        self.assertIn("关闭弹窗", text)
        self.assertIn("A: No / false\nB: Yes / true", text)
        for value in ("<|image_pad|>", "<|im_end|>"):
            with self.assertRaises(ValueError):
                vlx._prompt(processor, value, "Is the dialog gone?", 2)

    def test_label_positions_account_for_image_expansion_and_left_padding(self):
        text = "Goal\nA: No / false\nB: Yes / true\n\nReply"
        expanded = "x" * 20 + text
        offsets = [(0, 0)] * 3 + [(i, i + 1) for i in range(len(expanded))]
        for label, idx in zip(vlx._OPTIONS, vlx._label_positions(text, offsets), strict=True):
            self.assertEqual(idx, expanded.index(label) + len(label) - 1 + 3)

    def test_pointer_and_code_head_are_both_used(self):
        try:
            import torch
        except ImportError:
            self.skipTest("requires the VLX environment")

        pointer = {"gate": torch.ones(1), "key.weight": torch.eye(1), "query.weight": torch.eye(1)}
        weight = torch.tensor([[0.5], [0.]])
        hidden = torch.tensor([[[0.], [1.], [1.]], [[1.], [0.], [1.]]])
        yes, no = vlx._probabilities(hidden, [[0, 1], [0, 1]], weight, pointer, 1.0)
        self.assertAlmostEqual(yes, 0.62245933)
        self.assertAlmostEqual(no, 0.18242552)
        hidden[0, 0, 0] = float("nan")
        with self.assertRaises(ArithmeticError):
            vlx._probabilities(hidden, [[0, 1], [0, 1]], weight, pointer, 1.0)


if __name__ == "__main__":
    unittest.main()
