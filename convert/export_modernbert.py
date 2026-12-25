"""Export muscgab/modernbert-large-japanese-manga-char (safetensors) to ONNX for LabelDesk's text check.

LabelDesk writes this script into its private converter folder and runs it with the Python
environment set in AI -> Models...; the app itself only reads the ONNX file it writes.

    python export_modernbert.py --weights model.safetensors --config config.json \
        --rtd rtd_head.safetensors --out model.onnx

The network is written out here in plain PyTorch (ModernBERT: rotary attention, gated MLP,
LayerNorm without bias), so the export needs neither `transformers` nor its attention
back-ends, and the graph stays simple for ONNX Runtime. When `transformers` is installed the
script also compares its output with the reference implementation.

Inputs (int64, batch x length): `input_ids`, `attention_mask` (1 = real token) and
`target_ids` (the character each position is checked against). Outputs:

* `target_logp` [B, L]: log-probability the masked-LM head gives `target_ids` at each position.
* `top_logp`, `top_ids` [B, L, K]: the K most likely characters at each position.
* `rtd` [B, L]: logit of the replaced-token-detection head (the character looks substituted).

Unused vocabulary rows (ids from `--used` on, padding of the embedding table) never win.
"""
from __future__ import annotations

import argparse
import json
import math
import time
from pathlib import Path

import torch
import torch.nn.functional as F

TOP_K = 8


def log(msg: str) -> None:
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", flush=True)


def act(name: str):
    return {"silu": F.silu, "gelu": F.gelu, "gelu_new": lambda x: F.gelu(x, approximate="tanh"), "relu": F.relu}[name]


class Norm(torch.nn.Module):
    """LayerNorm with weight only (ModernBERT's norm_bias = false)."""

    def __init__(self, dim: int, eps: float):
        super().__init__()
        self.weight = torch.nn.Parameter(torch.ones(dim))
        self.eps = eps
        self.dim = dim

    def forward(self, x):
        # a fixed size (not x.shape), so the ONNX graph keeps it constant
        return F.layer_norm(x, (self.dim,), self.weight, None, self.eps)


def rotate_half(x):
    a, b = x.chunk(2, dim=-1)
    return torch.cat((-b, a), dim=-1)


class Layer(torch.nn.Module):
    def __init__(self, c: dict, first: bool):
        super().__init__()
        h, i = c["hidden_size"], c["intermediate_size"]
        self.heads = c["num_attention_heads"]
        self.h, self.d = h, h // self.heads
        self.attn_norm = torch.nn.Identity() if first else Norm(h, c["norm_eps"])
        self.Wqkv = torch.nn.Linear(h, 3 * h, bias=c.get("attention_bias", False))
        self.Wo = torch.nn.Linear(h, h, bias=c.get("attention_bias", False))
        self.mlp_norm = Norm(h, c["norm_eps"])
        self.Wi = torch.nn.Linear(h, 2 * i, bias=c.get("mlp_bias", False))
        self.Wo_mlp = torch.nn.Linear(i, h, bias=c.get("mlp_bias", False))
        self.act = act(c.get("hidden_activation", "gelu"))

    def forward(self, x, bias, cos, sin):
        b, n = x.shape[0], x.shape[1]
        d = self.d
        qkv = self.Wqkv(self.attn_norm(x)).view(b, n, 3, self.heads, d)
        q, k, v = qkv.permute(2, 0, 3, 1, 4).unbind(0)  # each [b, heads, n, d]
        q = q * cos + rotate_half(q) * sin
        k = k * cos + rotate_half(k) * sin
        w = torch.softmax((q @ k.transpose(-2, -1)) * (1.0 / math.sqrt(d)) + bias, dim=-1)
        a = (w @ v).transpose(1, 2).reshape(b, n, self.h)
        x = x + self.Wo(a)
        g_in, gate = self.Wi(self.mlp_norm(x)).chunk(2, dim=-1)
        return x + self.Wo_mlp(self.act(g_in) * gate)


class Checker(torch.nn.Module):
    def __init__(self, c: dict, rtd_act: str, used: int):
        super().__init__()
        h = c["hidden_size"]
        self.tok = torch.nn.Embedding(c["vocab_size"], h)
        self.emb_norm = Norm(h, c["norm_eps"])
        self.layers = torch.nn.ModuleList([Layer(c, i == 0) for i in range(c["num_hidden_layers"])])
        self.final_norm = Norm(h, c["norm_eps"])
        self.head_dense = torch.nn.Linear(h, h, bias=c.get("classifier_bias", False))
        self.head_norm = Norm(h, c["norm_eps"])
        self.head_act = act(c.get("classifier_activation", "gelu"))
        self.decoder_bias = torch.nn.Parameter(torch.zeros(c["vocab_size"]))
        self.rtd_dense = torch.nn.Linear(h, h, bias=False)
        self.rtd_norm = Norm(h, c["norm_eps"])
        self.rtd_out = torch.nn.Linear(h, 1)
        self.rtd_act = act(rtd_act)
        theta = c.get("global_rope_theta") or (c.get("rope_parameters") or {}).get("full_attention", {}).get("rope_theta", 10000.0)
        d = h // c["num_attention_heads"]
        self.register_buffer("inv_freq", 1.0 / (theta ** (torch.arange(0, d, 2, dtype=torch.float32) / d)), persistent=False)
        # rows past the used vocabulary never win
        keep = torch.zeros(c["vocab_size"])
        keep[used:] = -1e9
        self.register_buffer("unused", keep, persistent=False)

    def hidden(self, input_ids, attention_mask):
        n = input_ids.shape[1]
        x = self.emb_norm(self.tok(input_ids))
        pos = torch.arange(n, dtype=torch.float32, device=input_ids.device)
        freqs = pos[:, None] * self.inv_freq[None, :]
        emb = torch.cat((freqs, freqs), dim=-1)
        cos, sin = emb.cos()[None, None], emb.sin()[None, None]
        bias = (1.0 - attention_mask.to(torch.float32))[:, None, None, :] * -1e9
        for layer in self.layers:
            x = layer(x, bias, cos, sin)
        return self.final_norm(x)

    def forward(self, input_ids, attention_mask, target_ids):
        h = self.hidden(input_ids, attention_mask)
        logits = self.head_norm(self.head_act(self.head_dense(h))) @ self.tok.weight.t() + self.decoder_bias + self.unused
        logp = torch.log_softmax(logits, dim=-1)
        target_logp = torch.gather(logp, 2, target_ids.unsqueeze(-1)).squeeze(-1)
        top_logp, top_ids = torch.topk(logp, TOP_K, dim=-1)
        rtd = self.rtd_out(self.rtd_norm(self.rtd_act(self.rtd_dense(h)))).squeeze(-1)
        return target_logp, top_logp, top_ids, rtd


def load(args) -> tuple[Checker, dict, int]:
    from safetensors.torch import load_file

    c = json.loads(Path(args.config).read_text(encoding="utf-8"))
    used = args.used or c["vocab_size"]
    m = Checker(c, args.rtd_act, used)
    s = {k: v.float() for k, v in load_file(args.weights, device="cpu").items()}
    r = {k: v.float() for k, v in load_file(args.rtd, device="cpu").items()} if args.rtd else {}
    take = {
        "tok.weight": "model.embeddings.tok_embeddings.weight",
        "emb_norm.weight": "model.embeddings.norm.weight",
        "final_norm.weight": "model.final_norm.weight",
        "head_dense.weight": "head.dense.weight",
        "head_norm.weight": "head.norm.weight",
        "decoder_bias": "decoder.bias",
    }
    state = {k: s[v] for k, v in take.items()}
    for i in range(c["num_hidden_layers"]):
        p = f"model.layers.{i}."
        if i > 0:
            state[f"layers.{i}.attn_norm.weight"] = s[p + "attn_norm.weight"]
        for ours, theirs in [("Wqkv", "attn.Wqkv"), ("Wo", "attn.Wo"), ("Wi", "mlp.Wi"), ("Wo_mlp", "mlp.Wo")]:
            state[f"layers.{i}.{ours}.weight"] = s[p + theirs + ".weight"]
            if p + theirs + ".bias" in s:
                state[f"layers.{i}.{ours}.bias"] = s[p + theirs + ".bias"]
        state[f"layers.{i}.mlp_norm.weight"] = s[p + "mlp_norm.weight"]
    if r:
        state["rtd_dense.weight"] = r["dense.weight"]
        state["rtd_norm.weight"] = r["norm.weight"]
        state["rtd_out.weight"] = r["out.weight"]
        state["rtd_out.bias"] = r["out.bias"]
    missing, unexpected = m.load_state_dict(state, strict=False)
    missing = [k for k in missing if not (k.startswith("rtd_") and not r)]
    if missing or unexpected:
        raise SystemExit(f"weights do not fit: missing {missing[:5]}, unexpected {unexpected[:5]}")
    m.eval()
    return m, c, used


def compare_with_transformers(m: Checker, args, ids: torch.Tensor) -> None:
    try:
        from transformers import AutoModelForMaskedLM
    except Exception as e:  # optional
        log(f"transformers not available ({type(e).__name__}); skipping the comparison")
        return
    try:
        ref = AutoModelForMaskedLM.from_pretrained(str(Path(args.config).parent), attn_implementation="eager", dtype=torch.float32).eval()
    except Exception as e:
        # some transformers versions reject the saved rope settings: build it from the plain
        # numbers instead and take the weights directly
        log(f"transformers did not load the folder as is ({type(e).__name__}); building it from config.json")
        try:
            from safetensors.torch import load_file
            from transformers import ModernBertConfig, ModernBertForMaskedLM

            d = json.loads(Path(args.config).read_text(encoding="utf-8"))
            theta = float(d.get("global_rope_theta") or 10000.0)
            for k in ("rope_parameters", "layer_types", "global_attn_every_n_layers"):
                d.pop(k, None)
            # every layer attends to everything: a local window wider than the text is the same
            d["local_attention"] = 4 * int(d.get("max_position_embeddings", 256))
            d["rope_parameters"] = {n: {"rope_type": "default", "rope_theta": theta} for n in ("full_attention", "sliding_attention")}
            cfg = ModernBertConfig(**d)
            cfg._attn_implementation = "eager"
            ref = ModernBertForMaskedLM(cfg).float().eval()
            state = {k: v.float() for k, v in load_file(args.weights, device="cpu").items()}
            state.setdefault("decoder.weight", state["model.embeddings.tok_embeddings.weight"])
            missing, unexpected = ref.load_state_dict(state, strict=False)
            if [k for k in missing if "rotary" not in k and "inv_freq" not in k] or unexpected:
                raise RuntimeError(f"missing {missing[:3]}, unexpected {unexpected[:3]}")
        except Exception as e2:
            log(f"could not build the reference implementation ({type(e2).__name__}: {e2}); skipping the comparison")
            return
    with torch.no_grad():
        mask = torch.ones_like(ids)
        a = torch.log_softmax(ref(input_ids=ids, attention_mask=mask).logits[..., : m.unused.shape[0]] + m.unused, -1)
        h = m.hidden(ids, mask)
        b = torch.log_softmax(m.head_norm(m.head_act(m.head_dense(h))) @ m.tok.weight.t() + m.decoder_bias + m.unused, -1)
    diff = (a - b).abs().max().item()
    same = (a.argmax(-1) == b.argmax(-1)).float().mean().item()
    log(f"compared with transformers: largest difference {diff:.2e}, same best character {same * 100:.1f}%")
    if diff > 1e-2:
        raise SystemExit("this export does not match the reference implementation")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--weights", required=True)
    p.add_argument("--config", required=True)
    p.add_argument("--rtd", help="rtd_head.safetensors (replaced-token detection)")
    p.add_argument("--rtd-act", default="silu", choices=["silu", "gelu", "gelu_new", "relu"])
    p.add_argument("--used", type=int, default=19445, help="ids from here on are padding of the vocabulary")
    p.add_argument("--out", required=True)
    a = p.parse_args()
    log(f"PyTorch {torch.__version__}")
    m, c, used = load(a)
    log(f"{sum(x.numel() for x in m.parameters()) / 1e6:.0f} M parameters, {used} characters used of {c['vocab_size']}")
    ids = torch.tensor([[c.get("cls_token_id", 2)] + list(range(1000, 1012)) + [c.get("sep_token_id", 3)]], dtype=torch.long)
    compare_with_transformers(m, a, ids)
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    mask = torch.ones_like(ids)
    with torch.no_grad():
        want = m(ids, mask, ids)
        torch.onnx.export(
            m,
            (ids, mask, ids),
            str(out),
            input_names=["input_ids", "attention_mask", "target_ids"],
            output_names=["target_logp", "top_logp", "top_ids", "rtd"],
            dynamic_axes={n: {0: "batch", 1: "length"} for n in ["input_ids", "attention_mask", "target_ids", "target_logp", "top_logp", "top_ids", "rtd"]},
            opset_version=17,
            do_constant_folding=True,
            dynamo=False,
        )
    log(f"wrote {out} ({sum(f.stat().st_size for f in out.parent.glob(out.name + '*')) / 1e6:.0f} MB)")
    try:
        import numpy as np
        import onnxruntime as ort
    except Exception:
        log("onnxruntime not available here; LabelDesk checks the model when it first loads it")
        return
    s = ort.InferenceSession(str(out), providers=["CPUExecutionProvider"])
    feed = {"input_ids": ids.numpy(), "attention_mask": mask.numpy(), "target_ids": ids.numpy()}
    got = s.run(None, feed)
    worst = max(float(np.abs(g.astype(np.float64) - w.numpy().astype(np.float64)).max()) for g, w in zip(got, want) if g.dtype != np.int64)
    log(f"ONNX Runtime gives the same answer: largest difference {worst:.2e}")
    if worst > 1e-2:
        raise SystemExit("the ONNX model does not give the same answer as PyTorch")


if __name__ == "__main__":
    main()
