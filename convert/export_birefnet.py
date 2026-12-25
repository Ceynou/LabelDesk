"""Export muscgab/manga-text-mask-birefnet (glyph) to ONNX for LabelDesk's text masks.

LabelDesk writes this script into its converter folder and runs it with the Python environment
set in AI -> Models...; the model's own code (`modeling.py`, from its repository) builds the
network, the safetensors give the weights.

    python export_birefnet.py --repo <snapshot folder> --variant glyph --out model.onnx

The ONNX model takes a fixed 384x384 picture as raw RGB 0-255 (`image`) and returns the mask
logits (`mask_logits`, channel 0 is the mask; above 0 means text).

Two things are adjusted for the exporter. One step of the model cuts the picture into overlapping patches with `Tensor.unfold`, which the
ONNX exporter cannot write here. Patches followed by a 1x1 convolution are the same numbers as
one strided convolution over the padded picture, so that step is replaced by it; the script
checks the replaced model gives the original's answer before exporting. And `movedim` gets
positive axes (with a negative one the exporter writes an invalid transpose).
"""
from __future__ import annotations

import argparse
import sys
import time
from pathlib import Path

import torch

SIDE = 384


def log(msg: str) -> None:
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", flush=True)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--repo", required=True)
    p.add_argument("--variant", default="glyph", choices=["glyph", "coverage"])
    p.add_argument("--out", required=True)
    a = p.parse_args()
    repo = Path(a.repo).resolve()
    sys.path.insert(0, str(repo))
    import modeling  # the model's own code
    from modeling import BiRefNetV2B
    from safetensors.torch import load_file
    import torch.nn.functional as F

    log(f"PyTorch {torch.__version__}")
    model = BiRefNetV2B.from_config(repo / "config.json")
    model.load_state_dict(load_file(str(repo / f"manga-text-mask-birefnet-{a.variant}.safetensors"), device="cpu"), strict=True)
    model.eval()

    class Wrap(torch.nn.Module):
        def __init__(self, m):
            super().__init__()
            self.m = m

        def forward(self, x):
            return self.m(x / 255.0, auxiliary=False).mask_logits[:, :1]

    w = Wrap(model)
    x = torch.full((1, 3, SIDE, SIDE), 255.0)
    x[:, :, 150:230, 150:170] = 0.0
    x[:, :, 100:120, 60:260] = 0.0
    with torch.no_grad():
        original = w(x)

    def patches_as_conv(self, rgb):
        if not self.overlap:
            return original_forward(self, rgb)
        p, s = self.patch_size, self.stride
        padded = F.pad(rgb, (self.overlap,) * 4, mode="reflect")
        c = rgb.shape[1]
        if isinstance(self.compress, modeling.ConvNormAct):
            conv, norm = self.compress[0], self.compress[1]
            h = F.conv2d(padded, conv.weight.flatten(1).reshape(-1, c, p, p), conv.bias, stride=s).permute(0, 2, 3, 1)
            x_ = modeling._layer_norm_nhwc(h, norm, activate=len(self.compress) > 2).movedim(-1, 1)
        else:
            eye = torch.eye(c * p * p, dtype=rgb.dtype).reshape(c * p * p, c, p, p)
            x_ = self.compress(F.conv2d(padded, eye, stride=s))
        x_ = self.refine[0](x_)
        return self.refine[1].forward_nhwc(x_)

    original_forward = modeling.InwardReference._forward_nhwc
    modeling.InwardReference._forward_nhwc = patches_as_conv
    with torch.no_grad():
        same = float((w(x) - original).abs().max())
    log(f"patches as one convolution: largest difference {same:.2e}")
    if same > 1e-3:
        raise SystemExit("the replaced patch step does not give the original's answer")
    # the exporter writes movedim(-1, 1) as an invalid transpose (a negative axis): give it
    # the positive axes
    tensor_movedim = torch.Tensor.movedim

    def movedim(t, src, dst):
        n = t.dim()
        fix = lambda d: d % n if isinstance(d, int) else [x % n for x in d]
        return tensor_movedim(t, fix(src), fix(dst))

    torch.Tensor.movedim = movedim
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    with torch.no_grad():
        want = w(x)
        torch.onnx.export(w, (x,), str(out), input_names=["image"], output_names=["mask_logits"], opset_version=17, do_constant_folding=True, dynamo=False)
    log(f"wrote {out} ({out.stat().st_size / 1e6:.0f} MB)")
    try:
        import onnxruntime as ort
    except Exception:
        log("onnxruntime not available here; LabelDesk checks the model when it first loads it")
        return
    got = ort.InferenceSession(str(out), providers=["CPUExecutionProvider"]).run(None, {"image": x.numpy()})[0]
    diff = float(abs(got - want.numpy()).max())
    log(f"ONNX Runtime gives the same answer: largest difference {diff:.2e}")
    if diff > 1e-2:
        raise SystemExit("the ONNX model does not give the same answer as PyTorch")


if __name__ == "__main__":
    main()
