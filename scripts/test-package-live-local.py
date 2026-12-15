"""Offline regression checks for separate Nova and Jiandu model delivery."""
import hashlib
import importlib.util
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

spec = importlib.util.spec_from_file_location("package_live", Path(__file__).with_name("package-live-local.py"))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class PackageTests(unittest.TestCase):
    def test_program_never_fetches_or_embeds_shared_weights(self):
        with TemporaryDirectory() as folder, patch.object(package, "urlopen") as fetch:
            for name in ("nova", "nova.exe"):
                binary = Path(folder) / name
                binary.write_bytes(b"program")
                output = Path(folder) / (name + ".zip")
                with patch("sys.argv", ["package", "--shared", str(binary), str(output)]):
                    package.main()
                with ZipFile(output) as archive:
                    self.assertEqual(set(archive.namelist()), {name, "LICENSE"})
                    self.assertEqual(archive.read(name), binary.read_bytes())
            fetch.assert_not_called()

    def test_trim_keeps_single_characters_and_chinese_english_pieces_in_order(self):
        vocab = [(s, 0) for s in ["<s>", "▁Hello", "北京", "東京", "Москва", "▁会议", "ñ", "▁résumé", "<mask>"]]
        self.assertEqual(package.selected_indices(vocab), [0, 1, 2, 3, 5, 6, 8])
        self.assertEqual(sum(pair[0] for pair in package.TRIMMED.values()), 66_888_698)

    def test_model_layout_and_integrity(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            files = []
            for name, *_ in package.FILES:
                data = name.encode()
                (root / name).write_bytes(data)
                files.append((name, "offline", len(data), hashlib.sha256(data).hexdigest()))
            output = root / "model.zip"
            args = ["package", "--model-only", str(output), "--assets", folder]
            digests = {name: (size, sha) for name, _, size, sha in files[:2]}
            with patch.object(package, "FILES", files), patch.object(package, "TRIMMED", digests), patch("sys.argv", args):
                package.main()
                with ZipFile(output) as archive:
                    expected = {"models/minilm-zh-en-v1/" + f[0] for f in files}
                    self.assertEqual(set(archive.namelist()), expected | {"models/minilm-zh-en-v1/SOURCE.txt"})
                    self.assertIn(package.IDENTITY, archive.read(package.DIRECTORY + "/SOURCE.txt").decode())
                output.unlink()
                (root / "model.onnx").write_bytes(b"x" * len("model.onnx"))
                with self.assertRaises(ValueError):
                    package.main()
                self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
