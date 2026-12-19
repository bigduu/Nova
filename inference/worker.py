"""Offline request loop embedded after exactly one trusted backend by Nova."""


def _nova_main():
    import base64
    import contextlib
    import io
    import json
    import os
    import resource
    import statistics
    import sys
    import time
    from pathlib import Path

    from PIL import Image

    name, directory, *options = sys.argv[1:]
    live = options == ["--live"]
    output = sys.stdout

    def emit(event):
        print(json.dumps(event, allow_nan=False, ensure_ascii=False), file=output, flush=True)

    device = "mps" if name == "vlx" else "mlx"
    model = None
    limit = 32 * 1024 * 1024
    os.environ["HF_HUB_OFFLINE"] = "1"

    def decode(source):
        if isinstance(source, str):
            path = Path(source)
            if not path.is_file() or path.stat().st_size > limit:
                raise ValueError("expected a local image file up to 32 MiB")
        else:
            path = source
        with Image.open(path, formats=["JPEG", "PNG"]) as image:
            if image.width * image.height > 20_000_000:
                raise ValueError("image exceeds 20 megapixels")
            return image.convert("RGB")

    def ensure_loaded():
        nonlocal model
        if model is None:
            start = time.perf_counter()
            if live and name == "qwen":
                model = load(Path(directory), device,
                             progress=lambda n, total: emit({"layer": n, "total": total}))
            else:
                model = load(Path(directory), device)
            return round((time.perf_counter() - start) * 1000, 2)

    def predict(request):
        if live and name == "qwen" and "chat" in request:
            goal = request["chat"]
            if not isinstance(goal, str) or not goal.strip() or len(goal) > 8192:
                raise ValueError("invalid chat prompt")
            ensure_loaded()
            model(None, goal, on_text=lambda chunk: emit({"delta": chunk}))
            return {"done": True}

        instruction = request.get("instruction")
        if not isinstance(instruction, str) or not instruction.strip() or len(instruction) > 2048:
            raise ValueError("expected a short instruction")
        count = request.get("repeat", 1)
        if type(count) is not int or not 1 <= count <= 20:
            raise ValueError("repeat must be between 1 and 20")
        image = decode(io.BytesIO(base64.b64decode(request["jpeg_base64"], validate=True))
                       if "jpeg_base64" in request else request["image"])
        options = {}
        if name == "vlx":
            if request.get("before"):
                options["before"] = decode(request["before"])
            for key in ("effect_question", "stop_question"):
                if key in request:
                    options[key] = request[key]
        elif request.get("before"):
            raise ValueError("before requires vlx")
        if name == "dexter":
            if request.get("cursor") is not None:
                options["cursor"] = tuple(request["cursor"])
            if "max_predictions" in request:
                options["max_predictions"] = request["max_predictions"]

        def ms(start):
            return round((time.perf_counter() - start) * 1000, 2)

        load_ms = ensure_loaded()
        samples = []
        outputs = []
        for _ in range(count):
            start = time.perf_counter()
            # Backends materialize the prediction on CPU before returning.
            outputs.append(model(image, instruction, **options))
            samples.append(ms(start))
        warm = samples if load_ms is None else samples[1:]
        if device == "mlx":
            import mlx.core as mx
            gpu_bytes = mx.get_peak_memory()
        else:
            import torch
            gpu_bytes = torch.mps.current_allocated_memory()
        return {
            "model": name, "device": device, "size": image.size,
            "load_ms": load_ms, "inference_ms": samples,
            "warm_median_ms": statistics.median(warm) if warm else None,
            "peak_rss_bytes": resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
            ("mlx_peak_bytes" if device == "mlx" else "mps_active_bytes"): gpu_bytes,
            "results": outputs,
        }

    for line in sys.stdin.buffer:
        try:
            with contextlib.redirect_stdout(sys.stderr):
                response = predict(json.loads(line))
            emit(response)
        except Exception as exc:
            if live:
                emit({"error": type(exc).__name__})
                return
            emit({"error": f"{type(exc).__name__}: {exc}"})
            raise


if __name__ == "__main__":
    _nova_main()
