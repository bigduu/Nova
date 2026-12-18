"""Ground an instruction in one screenshot with Qwen3.5 and Apple MLX."""
import json


def _point(text, size):
    # Treat generated text as untrusted data. Never interpret actions or code.
    coords = json.loads(text.strip())
    if coords is None:
        return {"found": False}
    if (not isinstance(coords, list) or len(coords) != 2 or
            not all(type(x) is int and 0 <= x <= 1000 for x in coords)):
        raise ValueError("expected a single normalized point")
    x, y = (round(v * (extent - 1) / 1000) for v, extent in zip(coords, size))
    return {"found": True, "x": x, "y": y}


def load(path, device):
    if device != "mlx":
        raise ValueError("Qwen requires Apple silicon")
    import mlx.core as mx
    import mlx.nn as nn
    from mlx_vlm import load as load_vlm, generate
    from mlx_vlm.prompt_utils import apply_chat_template
    from mlx_vlm.structured import build_json_schema_logits_processor

    # Bound the Metal working set. Leave the vision tower and disk files intact.
    mx.set_cache_limit(256 << 20)
    # Materialize on CPU so Metal never waits on external disk I/O.
    with mx.stream(mx.cpu):
        model, processor = load_vlm(str(path), lazy=True, trust_remote_code=False)
        nn.quantize(model.language_model, bits=4, group_size=64,
                    class_predicate=lambda _, m: isinstance(m, (nn.Linear, nn.Embedding))
                    and m.weight.shape[-1] % 64 == 0)
        for layer in model.language_model.model.layers:
            mx.eval(layer.parameters())
        mx.eval(model.parameters())
    mx.clear_cache()

    # Prevent labels and Markdown from truncating a valid point. Always admit
    # null, and validate the range again before mapping to image coordinates.
    grammar = build_json_schema_logits_processor(processor.tokenizer, {
        "anyOf": [
            {"type": "null"},
            {"type": "array", "minItems": 2, "maxItems": 2,
             "items": {"type": "integer", "minimum": 0, "maximum": 1000}},
        ]
    })

    def predict(image, instruction):
        original = image.size
        frame = image.copy()
        frame.thumbnail((1024, 768))
        prompt = apply_chat_template(
            processor, model.config,
            "Locate the target of the following request in this screenshot. "
            "Return its center as a JSON array [x,y], each an integer normalized "
            "from 0 to 1000 relative to the full image. If absent return null. "
            "No other text. Request: " + instruction,
            num_images=1, enable_thinking=False,
        )
        result = generate(model, processor, prompt, image=[frame],
                          temperature=0, max_tokens=24, enable_thinking=False,
                          logits_processors=[grammar.clone()])
        try:
            point = _point(result.text, original)
        except ValueError:
            point = {"found": False, "invalid_output": result.text}
        return {**point, "tokens": result.generation_tokens, "language_bits": 4}

    return predict
