# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "pillow", "torch", "transformers"]
# ///
"""BlenderGym's scores of the pictures `aes eval --renders <dir>` wrote:

    uv run eval/blendergym/score.py <dir> [tasks.json]

PL is the mean squared difference of the RGB values in 0-1, N-CLIP one minus the cosine of two
pictures' CLIP ViT-B/32 features; both are 0 for the goal's own picture. A task's score is the
mean over its cameras, a category's the mean over its tasks. "start" is the untouched start
scene, in the data's own pictures of it, on the same tasks. A task with no pictures of a
condition is counted in "missing" and in no mean.
"""

import json
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np
import torch
from PIL import Image
from transformers import CLIPImageProcessor, CLIPModel

# Pinned: the scores are only comparable to published ones with this model.
MODEL = ("openai/clip-vit-base-patch32", "3d74acf9a28c67741b2f4f2ea7635f0aaf6f0268")


def read(path):
    return Image.open(path).convert("RGB")


def main(renders, tasks):
    root = tasks.parent
    clip = CLIPModel.from_pretrained(MODEL[0], revision=MODEL[1]).eval()
    process = CLIPImageProcessor.from_pretrained(MODEL[0], revision=MODEL[1])

    @torch.no_grad()
    def features(images):
        pixels = process(images=images, return_tensors="pt")["pixel_values"]
        found = clip.visual_projection(clip.vision_model(pixel_values=pixels).pooler_output)
        return found / found.norm(dim=-1, keepdim=True)

    def score(made, goal):
        a, b = read(made), read(goal)
        if a.size != b.size:
            raise SystemExit(f"{made} is {a.size}, {goal} is {b.size}")
        pl = float(np.mean((np.asarray(a, np.float32) / 255 - np.asarray(b, np.float32) / 255) ** 2))
        one, two = features([a, b])
        return pl, 1 - float(one @ two)

    conditions = sorted(d.name for d in renders.iterdir() if d.is_dir())
    of = {t["id"]: t for t in json.loads(tasks.read_text("utf8"))}
    table, missing = defaultdict(list), defaultdict(int)
    run = sorted({d.name for c in conditions for d in (renders / c).iterdir() if d.name in of})
    for task in run:
        views = (root / of[task]["reference"]).parent.parent
        numbers = [c.removeprefix("Camera") for c in of[task]["cameras"]]
        for condition in ["start", *conditions]:
            made = [
                views / "start" / f"render{n}.png" if condition == "start" else renders / condition / task / f"Camera{n}.png"
                for n in numbers
            ]
            if not all(p.is_file() for p in made):
                missing[task.rstrip("0123456789"), condition] += 1
                continue
            scores = [score(p, views / "goal" / f"render{n}.png") for p, n in zip(made, numbers)]
            pl, nclip = np.mean(scores, axis=0)
            table[task.rstrip("0123456789"), condition].append((pl, nclip))
            print(f"{task:14} {condition:6} PL {pl:.5f}  N-CLIP {nclip:.5f}  {len(numbers)} views")
    print(f"\n{'category':12} {'':6} {'PL':>9} {'N-CLIP':>9} {'tasks':>6} {'missing':>8}")
    for key in sorted(set(table) | set(missing)):
        pl, nclip = np.mean(table[key], axis=0) if table[key] else (float("nan"),) * 2
        print(f"{key[0]:12} {key[1]:6} {pl:9.5f} {nclip:9.5f} {len(table[key]):6} {missing[key]:8}")


if __name__ == "__main__":
    here = Path(__file__).parent
    main(Path(sys.argv[1]), Path(sys.argv[2] if len(sys.argv) > 2 else here / "data" / "tasks.json"))
