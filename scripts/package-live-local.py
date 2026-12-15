"""Build an optional offline Nova ZIP. Never runs on a user's first launch."""
import argparse
import hashlib
import json
import re
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

MODEL = "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2"
REVISION = "e8f8c211226b894fcb81acc59f3b34ba3efd5f42"
BASE = f"https://huggingface.co/{MODEL}/resolve/{REVISION}"
# This fixed ONNX graph contains portable quantized operators. RTen selects
# the CPU kernels at runtime. The model pack is shared by the desktop targets.
FILES = [
    ("model.onnx", BASE + "/onnx/model_qint8_arm64.onnx", 118412398,
     "783fea82d71a58179b830a4dbd2d58447e640609e98eedf9ffa12622d375a672"),
    ("tokenizer.json", BASE + "/tokenizer.json", 9081518,
     "2c3387be76557bd40970cec13153b3bbf80407865484b209e655e5e4729076b8"),
    ("LICENSE-2.0.txt", "https://www.apache.org/licenses/LICENSE-2.0.txt", 11358,
     "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"),
]


DIRECTORY = "models/minilm-zh-en-v1"
IDENTITY = "minilm-l12-v2-e8f8c211-zh-en-106185-int8-384-v1"
TRIMMED = {
    "model.onnx": (63_173_230, "432450db271d4c5074c231bd5d6dee1348b18fee69d0f09532277093204a6bec"),
    "tokenizer.json": (3_715_468, "062c7107ab948333c3b57b58a23aedc5bcfd66f1b78b2e9d6864e486df76a4f5"),
}


def verified(name, data, size, digest):
    if len(data) != size or hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Bad size or SHA-256 for {name}")
    return data


def selected_indices(vocab):
    # Retain all single characters, special tokens and English/Chinese pieces.
    # Order is significant: row i must still encode token i after the cut.
    keep = re.compile(r"[\x00-\x7F▁\u4e00-\u9fff]+")
    return [i for i, (text, _) in enumerate(vocab) if len(text) == 1 or keep.fullmatch(text)]


def trim(files):
    # The pack builder alone needs ONNX. Clients and the host run in Rust.
    import onnx
    from onnx import numpy_helper

    tokenizer = json.loads(files["tokenizer.json"])
    vocab = tokenizer["model"]["vocab"]
    indices = selected_indices(vocab)
    if len(indices) != 106_185:
        raise ValueError("Unexpected vocabulary for the pinned multilingual MiniLM")
    remap = {old: new for new, old in enumerate(indices)}
    tokenizer["model"]["vocab"] = [vocab[i] for i in indices]
    for token in tokenizer["added_tokens"]:
        token["id"] = remap[token["id"]]
    files["tokenizer.json"] = json.dumps(
        tokenizer, ensure_ascii=False, separators=(",", ":")
    ).encode("utf-8")

    model = onnx.load_model_from_string(files.pop("model.onnx"))
    table, = (t for t in model.graph.initializer
              if t.name == "embeddings.word_embeddings.weight_quantized")
    table.CopyFrom(numpy_helper.from_array(numpy_helper.to_array(table)[indices], name=table.name))
    onnx.checker.check_model(model)
    files["model.onnx"] = model.SerializeToString()


def add_model(archive, assets):
    files = {}
    ready = assets and (assets / "model.onnx").stat().st_size == TRIMMED["model.onnx"][0]
    for name, url, size, digest in FILES:
        if ready and name in TRIMMED:
            size, digest = TRIMMED[name]
        source = (assets / name).open("rb") if assets else urlopen(url, timeout=90)
        with source:
            files[name] = verified(name, source.read(size + 1), size, digest)
    if not ready:
        trim(files)
    for name, (size, digest) in TRIMMED.items():
        verified(name, files[name], size, digest)
    files["SOURCE.txt"] = (
        f"{MODEL}\n{REVISION}\nApache-2.0\n{IDENTITY}\n"
        "Modified vocabulary and corresponding quantized embedding rows "
        "for Chinese and English (106185 tokens).\n"
        + "\n".join(url for _, url, _, _ in FILES) + "\n"
        + "".join(f"{digest}  {name}\n" for name, (_, digest) in TRIMMED.items()))
    for name in sorted(files):
        entry = ZipInfo(f"{DIRECTORY}/{name}")
        entry.create_system = 3
        entry.external_attr = 0o100644 << 16
        archive.writestr(entry, files[name], compress_type=ZIP_DEFLATED, compresslevel=6)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?")
    parser.add_argument("output", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--shared", action="store_true",
                      help="Package Nova alone for systems with Jiandu's shared MiniLM files")
    mode.add_argument("--model-only", action="store_true",
                      help="Package the shared model for extraction into ~/.bamboo")
    parser.add_argument("--assets", type=Path, help="Use an offline directory of verified assets")
    args = parser.parse_args()
    if args.shared and args.assets:
        parser.error("--shared does not read or package model files")
    if args.model_only:
        if args.binary:
            parser.error("--model-only requires only an output path")
    elif not args.binary or args.binary.name not in ("nova", "nova.exe") or not args.binary.is_file():
        parser.error("Expected a built nova or nova.exe")
    with args.output.open("xb") as output:
        try:
            with ZipFile(output, "w", ZIP_DEFLATED, compresslevel=6) as archive:
                if args.binary:
                    archive.write(args.binary, args.binary.name)
                    archive.write(Path(__file__).resolve().parents[1] / "LICENSE", "LICENSE")
                if not args.shared:
                    add_model(archive, args.assets)
        except BaseException:
            output.close()
            args.output.unlink()
            raise
    print(f"{args.output}  {args.output.stat().st_size:,} bytes")


if __name__ == "__main__":
    main()
